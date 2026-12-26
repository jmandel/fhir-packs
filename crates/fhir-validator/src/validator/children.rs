//! Matching an element's children with their definitions, and counting them.

use super::node::El;
use super::path::{steps, Path};
use super::report::{Messages, Place};
use super::scope::Scope;
use super::text::is_absolute_url;
use super::{Children, Definition, Failure, Result, Structure, Validator};
use crate::definitions::{ext, type_url, DiscriminatorKind, ElementDefinition, SlicingRules, FHIR_SD};
use crate::element::Format;
use crate::fhirpath::text::ParseNumber;
use crate::json::Node;
use crate::message::{Explanations, Reason, Severity, ValidationMessage};
use crate::{hint_plural, msg, rule, rule_plural, tree, warning};
use std::rc::Rc;
use std::sync::Arc;

/// Children whose names come from the definitions that describe them.
const EXTENSION_STYLE: &[&str] = &[
    "http://hl7.org/fhir/tools/StructureDefinition/extension-style",
    "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-extension-style",
];
const NO_ORDER: &[&str] = &[
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-xml-no-order",
    "http://hl7.org/fhir/tools/StructureDefinition/xml-no-order",
];

/// A child, and the definitions found for it.
pub struct Child {
    pub el: El,
    pub path: String,
    /// Index among siblings of the same name, if it can repeat.
    pub count: Option<usize>,
    /// The most specific definition: that of the slice if it matched one.
    pub definition: Option<Definition>,
    /// The definition that is sliced, if a slice matched.
    pub slice: Option<Definition>,
    /// It did not match any slice so far.
    is_additional: bool,
    /// Position of the definition. All slices have that of the sliced element.
    index: usize,
    slice_index: usize,
    /// Why slices did not match.
    slice_info: Vec<ValidationMessage>,
}

impl Child {
    pub(super) fn place(&self) -> Place {
        Place::new(self.el.line, self.el.col, &*self.path)
    }
}

/// The slicing that the definitions being looked at belong to.
struct Slicer {
    definition: Definition,
    slices: Vec<Definition>,
    offset: usize,
}

/// Whether two references are to the same definition.
fn same(a: &Definition, b: &Definition) -> bool {
    Arc::ptr_eq(a, b)
}

impl Validator {
    pub(super) fn list_children(&self, el: &El, path: &Path) -> Vec<Child> {
        let steps = steps(&self.context, &path.literal(), el);
        let child = |s: super::path::Step| Child {
            el: s.el,
            path: s.path,
            count: s.count,
            definition: None,
            slice: None,
            is_additional: false,
            index: 0,
            slice_index: 0,
            slice_info: Vec::new(),
        };
        crate::budget::collect(steps.into_iter().map(child))
    }

    /// Finds the definition of each child. Gives the paths of definitions whose slicing cannot be
    /// evaluated, so that they are not counted.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn assign_children(
        &self,
        scope: &Scope,
        m: &mut Messages,
        profile: &Structure,
        el: &El,
        path: &Rc<Path>,
        definitions: &Children,
        children: &mut [Child],
        ok: &mut bool,
    ) -> Result<Vec<String>> {
        if self.has_named_children(&el.property.definition)? {
            self.assign_named(m, profile, path, definitions, children, ok)?;
            return Ok(Vec::new());
        }
        let mut slicer: Option<Slicer> = None;
        let mut unsupported = false;
        let mut problems = Vec::new();
        for (i, definition) in definitions.list.iter().enumerate() {
            let same_path = slicer.as_ref().is_some_and(|s| s.definition.path == definition.path);
            if definition.slicing.is_some() {
                if same_path {
                    return Err(sliced_twice(profile, scope, slicer.as_ref().map(|s| &s.definition)));
                }
                let later = definitions.list[i + 1..].iter().filter(|d| d.path == definition.path);
                slicer = Some(Slicer { definition: definition.clone(), slices: later.cloned().collect(), offset: i });
            } else if !same_path {
                slicer = None;
            }
            for child in children.iter_mut() {
                let matched = match &slicer {
                    Some(s) if !same(&s.definition, definition) => {
                        if !self.name_matches(&child.el.name, definition.tail(), definition) {
                            continue;
                        }
                        let info = &mut child.slice_info;
                        let result = crate::context::if_clear(|| {
                            self.slice_matches(scope, info, &child.el, &child.path, &s.definition, &s.slices, definition, profile, path, m)
                        });
                        let result = result.map_err(|e| if e.is_of_the_machine() { Failure::Exception(e.reason().into()) } else { e });
                        match self.caught(result) {
                            Ok(true) => {
                                child.slice = Some(s.definition.clone());
                                child.is_additional = false;
                                true
                            }
                            Ok(false) => {
                                child.is_additional |= child.slice.is_none();
                                false
                            }
                            Err(e) => {
                                *ok = rule!(m, "processing", child.place(), false, "SLICING_CANNOT_BE_EVALUATED", e);
                                unsupported = true;
                                problems.push(definition.path.clone());
                                false
                            }
                        }
                    }
                    _ => {
                        if let Some(why) = &definition.json_name_fault {
                            return Err(Failure::Exception(why.clone()));
                        }
                        // JAVA-BUG(old-extension-for-json-names): the older URL of the extension is not looked for, so
                        // such an element is not allowed under its name. Right would be to take both, as elsewhere.
                        let own = definition.json_name.as_deref().filter(|_| tree::has_extension(&definition.source, ext::JSON_NAME[0]));
                        let name = own.unwrap_or_else(|| definition.tail());
                        self.name_matches(&child.el.name, name, definition)
                    }
                };
                if matched {
                    *ok &= assign(m, child, profile, definition, slicer.as_ref(), i);
                }
            }
        }
        self.report_unassigned(m, profile, definitions, children, slicer.as_ref(), unsupported, ok)?;
        Ok(problems)
    }

    /// Reports children without a definition, that match no slice, or that are out of order.
    #[allow(clippy::too_many_arguments)]
    fn report_unassigned(
        &self,
        m: &mut Messages,
        profile: &Structure,
        definitions: &Children,
        children: &mut [Child],
        slicer: Option<&Slicer>,
        unsupported: bool,
        ok: &mut bool,
    ) -> Result<()> {
        let versioned = profile.versioned_url();
        let in_profile = format!("defined in the profile {versioned}");
        let ordered = !crate::tree::is_flagged(&profile.source, NO_ORDER)
            // The mapping language has its own order.
            && children.first().is_none_or(|c| c.el.tree.format != Format::Fml);
        let mut last: Option<(usize, String)> = None;
        let mut last_slice: Option<usize> = None;
        for child in children.iter_mut() {
            let definition = child.definition.clone();
            // A slicing that does not state its rules is open (ruling `slicing-without-rules`).
            let rules = definition.as_ref().and_then(|d| d.slicing.as_ref()).and_then(|s| s.rules).unwrap_or(SlicingRules::Open);
            if !unsupported {
                match &definition {
                    Some(d) if child.is_additional => match rules {
                        // JAVA-BUG(anything-before-the-end): right would be to ask for `openAtEnd` whether an element
                        // of a slice follows.
                        SlicingRules::Open | SlicingRules::OpenAtEnd => {
                            if !is_magic_coding(d, profile) && !self.is_generic_extension(child, profile) {
                                let info = std::mem::take(&mut child.slice_info);
                                hint_about_slices(m, child, &in_profile, slicer, info);
                            }
                        }
                        SlicingRules::Closed => {
                            let why = summary_of_slices(&child.slice_info);
                            let id = "Validation_VAL_Profile_NotSlice";
                            *ok &= rule!(m, "invalid", child.place(), false, id, &in_profile, why);
                        }
                    },
                    _ if !definitions.source.is_abstract => {
                        let id = "Validation_VAL_Profile_NotAllowed";
                        *ok &= rule!(m, "not-supported", child.place(), definition.is_some(), id, &versioned);
                    }
                    _ => {}
                }
            }
            let is_attribute = definition.as_ref().is_some_and(|d| d.representation.iter().any(|r| r == "xmlAttr"));
            let position = last.as_ref().map(|(i, _)| *i);
            if ordered {
                // JSON has no order; the parser puts elements in the order of their definitions.
                let in_order = definition.is_none()
                    || position.is_none_or(|p| child.index >= p)
                    || is_attribute;
                let before = last.as_ref().map_or("(null)", |(_, name)| name);
                let id = "Validation_VAL_Profile_OutOfOrder";
                *ok &= rule!(m, "invalid", child.place(), in_order, id, &versioned, &child.el.name, before);
            }
            if let Some(slice) = child.slice.as_ref().filter(|_| position == Some(child.index)) {
                if slice.slicing.as_ref().and_then(|s| s.ordered) == Some(true) {
                    let in_order = definition.is_none()
                        || last_slice.is_none_or(|l| child.slice_index >= l)
                        || is_attribute;
                    let id = "Validation_VAL_Profile_SliceOrder";
                    *ok &= rule!(m, "invalid", child.place(), in_order, id, &versioned, &child.el.name);
                }
            }
            if definition.is_none() || !is_attribute {
                last = Some((child.index, child.el.name.clone()));
            }
            last_slice = child.slice.as_ref().map(|_| child.slice_index);
        }
        Ok(())
    }

    /// Whether a child called `name` can be described by a definition with this last step.
    fn name_matches(&self, name: &str, tail: &str, definition: &ElementDefinition) -> bool {
        let Some(base) = tail.strip_suffix("[x]") else { return name == tail };
        let Some(suffix) = name.strip_prefix(base) else { return false };
        let is_declared = || {
            definition.types.iter().any(|t| {
                super::text::capitalize(t.code.rsplit('/').next().unwrap_or(&t.code)) == suffix
            })
        };
        suffix.is_empty()
            || is_declared()
            || self.context.is_primitive(&super::text::uncapitalize(suffix))
            || self.is_data_type(suffix)
    }

    /// Whether this is the name of a complex type.
    pub(super) fn is_data_type(&self, name: &str) -> bool {
        let sd = self.context.fetch_structure(&type_url(name), None);
        sd.is_some_and(|sd| !sd.constraint && sd.kind == crate::definitions::SdKind::Complex)
    }

    /// Extensions that can be used anywhere can also be used in extensions, whose definitions do
    /// not mention them.
    fn is_generic_extension(&self, child: &Child, profile: &Structure) -> bool {
        let base = profile.base.as_deref().unwrap_or_default();
        let is_extension = profile.is_extension_definition()
            && base.split('|').next() == Some("http://hl7.org/fhir/StructureDefinition/Extension")
            && child.el.fhir_type(&self.context) == "Extension";
        let url = child.el.text("url").filter(|u| is_extension && is_absolute_url(u));
        let Some(sd) = url.and_then(|u| self.extension_definition(u.split('|').next().unwrap_or(&u))) else {
            return false;
        };
        self.contexts_so_far(&sd).iter().filter(|(kind, ..)| kind == "element").any(|(_, expression, _)| {
            let name = expression.split_once('#').map_or(expression.as_str(), |(_, n)| n);
            name == "Element" || name == "Extension"
        })
    }

    /// The latest definition of an extension, whichever the profile depends on.
    pub(super) fn extension_definition(&self, url: &str) -> Option<Structure> {
        self.find_profile(url, None)
    }

    /// Whether the definition of an element says so, or else that of its type.
    fn has_named_children(&self, definition: &Definition) -> Result<bool> {
        let style = |node: &Node| Ok(tree::only_text_of(node, EXTENSION_STYLE).map_err(Failure::Exception)? == Some("named-elements"));
        let has_style = |node: &Node| crate::definitions::has_extension(node, EXTENSION_STYLE);
        if has_style(&definition.source) {
            return style(&definition.source);
        }
        let [t] = &definition.types[..] else { return Ok(false) };
        self.fetch_type(&t.code).filter(|sd| has_style(&sd.source)).map_or(Ok(false), |sd| style(&sd.source))
    }

    /// Children that are extensions with their own names, as in logical models.
    fn assign_named(
        &self,
        m: &mut Messages,
        profile: &Structure,
        path: &Rc<Path>,
        definitions: &Children,
        children: &mut [Child],
        ok: &mut bool,
    ) -> Result<()> {
        let mut named = None;
        for d in &definitions.list {
            if tree::only_text_of(&d.source, EXTENSION_STYLE).map_err(Failure::Exception)? == Some("named-elements") {
                named = Some(d);
            }
        }
        let Some(definition) = named else {
            let id = "VALIDATION_VAL_NAMED_EXTENSIONS_NOT_FOUND";
            *ok = rule!(m, "not-supported", path, false, id, definitions.source.versioned_url());
            return Ok(());
        };
        for child in children {
            let property = child.el.property.clone();
            let sd = &property.structure;
            let mut contexts: Vec<String> = Vec::new();
            if !self.is_named_type(sd, definition)? {
                let id = "VALIDATION_VAL_NAMED_EXTENSIONS_BAD_TYPE";
                let (source, types) = (definitions.source.versioned_url(), definition.type_summary());
                *ok = rule!(m, "not-supported", path, false, id, source, &definition.path, types, &sd.type_name);
            } else if !is_in_context(sd, profile, path, &mut contexts) {
                let id = "VALIDATION_VAL_NAMED_EXTENSIONS_BAD_CONTEXT";
                contexts.sort();
                contexts.dedup();
                let (contexts, places) = (contexts.join(","), path.logical().into_iter().collect::<Vec<_>>().join(","));
                *ok = rule!(m, "not-supported", path, false, id, sd.versioned_url(), &definition.path, contexts, places);
            } else {
                let id = "VALIDATION_VAL_NAMED_EXTENSIONS_NO_CONTEXT";
                warning!(m, "not-supported", path, !sd.context.is_empty(), id, sd.versioned_url());
                child.definition = Some(property.definition.clone());
            }
        }
        Ok(())
    }

    fn is_named_type(&self, sd: &Structure, definition: &ElementDefinition) -> Result<bool> {
        let codes = || definition.types.iter().map(|t| t.code.as_str());
        for sd in self.lineage(sd.clone()) {
            let sd = sd?;
            if codes().any(|c| c == sd.url || c == sd.versioned_url()) {
                return Ok(true);
            }
        }
        Ok(codes().any(|c| c == "Base" || c == format!("{FHIR_SD}Base")))
    }

    // ---- cardinality

    pub(super) fn check_cardinalities(
        &self,
        m: &mut Messages,
        profile: &Structure,
        el: &El,
        path: &Path,
        definitions: &Children,
        children: &[Child],
        problems: &[String],
    ) -> Result<bool> {
        let mut ok = true;
        let versioned = profile.versioned_url();
        let at = || (el, path.literal());
        for d in &definitions.list {
            if d.representation.iter().any(|r| r == "xhtml" || r == "xmlText") {
                continue;
            }
            let count = self.count(profile, d, children);
            let label = d.source.str_at("label");
            let problem = problems.contains(&d.path);
            let (min, name) = (d.min(), d.slice_name.as_deref());
            if min > 0 && problem {
                let enough = count as i64 >= i64::from(min);
                let id = "Validation_VAL_Profile_NoCheckMin";
                hint_plural!(m, "not-supported", at(), enough, count, id,
                    &versioned, &d.path, d.shown_id(), name, label, &*path.literal(), min.to_string());
            } else if min > 0 && (count as i64) < i64::from(min) && !el.tree.has_unread_child(el.id, d.tail().trim_end_matches("[x]")) {
                ok = false;
                self.report_too_few(m, profile, el, path, d, count)?;
            }
            let Some(max) = d.max.as_deref().filter(|max| !matches!(*max, "" | "*")) else { continue };
            let limit: i64 = max.parse_number().map_err(|_| Failure::from(format!("For input string: \"{max}\"")))?;
            let few_enough = count as i64 <= limit;
            if problem {
                let id = "Validation_VAL_Profile_NoCheckMax";
                hint_plural!(m, "not-supported", at(), few_enough, count, id,
                    &versioned, &d.path, d.shown_id(), name, label, &*path.literal(), max);
            } else {
                let id = "Validation_VAL_Profile_Maximum";
                ok &= rule_plural!(m, "structure", at(), few_enough, count, id,
                    &versioned, &d.path, d.shown_id(), name, label, &*path.literal(), max, count.to_string());
            }
        }
        Ok(ok)
    }

    /// How many children have this definition, or are in one of its slices.
    fn count(&self, profile: &Structure, d: &Definition, children: &[Child]) -> usize {
        let slices = match (&d.slicing, profile.index_like(d)) {
            (Some(_), Some(i)) => profile.slices(i),
            _ => Vec::new(),
        };
        let is = |a: &Definition, b: &Definition| same(a, b) || (!a.id.is_empty() && a.id == b.id);
        let counts = |c: &&Child| {
            c.definition.as_ref().is_some_and(|found| is(found, d) || slices.iter().any(|s| is(found, s)))
        };
        children.iter().filter(counts).count()
    }

    fn report_too_few(
        &self,
        m: &mut Messages,
        profile: &Structure,
        el: &El,
        path: &Path,
        d: &Definition,
        count: usize,
    ) -> Result<()> {
        let at = (el, path.literal());
        let versioned = profile.versioned_url();
        let label = d.source.str_at("label");
        let Some(name) = d.slice_name.as_deref() else {
            let id = "Validation_VAL_Profile_Minimum";
            rule_plural!(m, "structure", at, false, count, id,
                versioned, &d.path, d.shown_id(), None::<&str>, label, &*path.literal(), d.min());
            return Ok(());
        };
        if is_magic_coding(d, profile) {
            let code = self.fixed_loinc_code(d, profile)?;
            rule!(m, "structure", at, false, "VALIDATION_VAL_PROFILE_MINIMUM_MAGIC", name, code, versioned);
            return Ok(());
        }
        let min = d.min() as usize;
        let is_extension = matches!(d.types.as_slice(), [t] if t.raw_code == "Extension" && t.profiles.len() == 1);
        if is_extension {
            let url = &d.types[0].profiles[0];
            let sd = self.find_profile(url, d.types[0].source_for(url, profile)?);
            // Java takes for granted that the profile is one of an extension with a fixed URL (`slice-by-what-is-no-extension`).
            let fixed = sd.as_ref().and_then(|sd| sd.elements_or_none().iter().find(|e| e.path == "Extension.url")?.fixed());
            let url = fixed.map_or_else(|| Some(url.clone()), |f| f.text().map(str::to_string));
            let id = "Validation_VAL_Profile_Minimum_SLICE_EXT";
            rule_plural!(m, "structure", at, false, min, id,
                versioned, &d.path, d.shown_id(), name, label, &*path.literal(), count, url);
        } else {
            let id = "Validation_VAL_Profile_Minimum_SLICE";
            rule_plural!(m, "structure", at, false, min, id,
                versioned, &d.path, d.shown_id(), name, label, &*path.literal(), count);
        }
        Ok(())
    }

    fn fixed_loinc_code(&self, d: &Definition, profile: &Structure) -> Result<String> {
        let fixed = d.fixed().filter(|f| f.type_name == "Coding").and_then(|f| f.value);
        if let Some(c) = fixed.filter(|c| c.str_at("system") == Some("http://loinc.org")) {
            return Ok(c.str_at("code").unwrap_or("null").to_string());
        }
        let children = self.children(profile, d, true)?;
        let code = children.list.iter().find(|t| t.path.ends_with(".code") && t.fixed().is_some());
        Ok(code.and_then(|t| t.fixed()?.text().map(str::to_string)).unwrap_or_else(|| "??".into()))
    }
}

/// Records that a child has this definition, unless it already has an unrelated one.
fn assign(
    m: &mut Messages,
    child: &mut Child,
    profile: &Structure,
    definition: &Definition,
    slicer: Option<&Slicer>,
    index: usize,
) -> bool {
    let mut update = true;
    if let Some(old) = &child.definition {
        let is_slicer = slicer.is_some_and(|s| same(old, &s.definition));
        let is_type = || {
            old.path.ends_with("[x]") && definition.path.starts_with(&old.path.replace("[x]", ""))
        };
        let mut fits = is_slicer || is_type();
        let names = (old.slice_name.as_deref(), definition.slice_name.as_deref());
        if let (false, (Some(before), Some(now))) = (fits, names) {
            // A slice can be sliced again.
            // JAVA-BUG(slice-that-is-sliced-again): the part takes the place of its slice, which is then missing. Right
            // would be to count it for both.
            if now.starts_with(&format!("{before}/")) {
                fits = true;
            } else if before.starts_with(&format!("{now}/")) {
                (fits, update) = (true, false);
            }
        }
        let id = "Validation_VAL_Profile_MatchMultiple";
        let (before, now) = (names.0.unwrap_or_default().to_string(), names.1.unwrap_or_default());
        if !rule!(m, "invalid", child.place(), fits, id, profile.versioned_url(), before, now) {
            return false;
        }
    }
    if update {
        child.definition = Some(definition.clone());
        match (&child.slice, slicer) {
            (Some(_), Some(s)) => {
                child.index = s.offset;
                child.slice_index = index - (s.offset + 1);
            }
            _ => child.index = index,
        }
    }
    true
}

fn sliced_twice(profile: &Structure, scope: &Scope, slicer: Option<&Definition>) -> Failure {
    let mut place = format!("profile {}", profile.versioned_url());
    if let Some(id) = scope.resource.id_text().filter(|id| !id.is_empty()) {
        place += &format!("; instance {id}");
    }
    let (path, id) = slicer.map(|s| (s.path.as_str(), s.id.as_str())).unwrap_or_default();
    msg!("Slice_encountered_midway_through_set_path___id___", path, id, place).into()
}

/// The core profiles slice this element to state the LOINC code that vital signs need.
fn is_magic_coding(d: &ElementDefinition, profile: &Structure) -> bool {
    profile.url.starts_with(FHIR_SD) && d.path == "Observation.code.coding"
}

fn is_in_context(sd: &Structure, profile: &Structure, path: &Path, contexts: &mut Vec<String>) -> bool {
    if sd.context.iter().all(|c| tree::is_empty(&c.source)) {
        return true;
    }
    for c in &sd.context {
        let mut expression = c.expression.as_str();
        if c.kind == "element" {
            if let Some((url, rest)) = expression.split_once('#') {
                if url != profile.url {
                    continue;
                }
                expression = rest;
            }
        }
        let kind = if c.kind.is_empty() { "?" } else { &c.kind };
        contexts.push(format!("{kind}:{}", if c.expression.is_empty() { crate::definitions::NULL } else { expression }));
        // JAVA-BUG(context-with-a-model): right would be to compare what is left of the expression without the URL.
        if c.kind == "element" && path.is_described_by(&c.expression) {
            return true;
        }
    }
    false
}

fn hint_about_slices(
    m: &mut Messages,
    child: &Child,
    in_profile: &str,
    slicer: Option<&Slicer>,
    info: Vec<ValidationMessage>,
) {
    let by_profile = slicer.is_some_and(|s| is_by_profile(&s.definition));
    let critical = by_profile || info.iter().any(|m| m.slicing_hint && m.critical);
    let text = msg!("This_element_does_not_match_any_known_slice_", in_profile);
    let named = in_profile.replacen("defined", "Defined", 1);
    let reason = Reason::Introduced(msg!("This_element_does_not_match_any_known_slice_", &named));
    slicing_hint(m, "informational", child.place(), critical, text, info.into(), reason);
}

/// Whether slices are told apart by the profiles that elements conform to.
pub fn is_by_profile(d: &ElementDefinition) -> bool {
    let discriminators = d.slicing.iter().flat_map(|s| &s.discriminators);
    discriminators.into_iter().any(|d| d.kind == Some(DiscriminatorKind::Profile))
}

/// Explains why something did not match.
pub fn slicing_hint(
    m: &mut Messages,
    code: &'static str,
    at: Place,
    critical: bool,
    text: String,
    info: Explanations,
    reason: Reason,
) {
    if !m.wants(Severity::Information) {
        return;
    }
    let mut message = ValidationMessage::new(Severity::Information, code, (at.line, at.col), Some(at.path), text);
    message.message_id = Some("Details_for__matching_against_Profile_".into());
    message.slicing_hint = true;
    message.critical = critical;
    message.slice_info = info;
    message.reason = reason;
    m.add(message);
}

fn summary_of_slices(info: &[ValidationMessage]) -> String {
    let relevant = info.iter().filter(|m| m.severity.is_error() || m.slicing_hint);
    let text = |m: &ValidationMessage| format!("{}: {}", m.location.as_deref().unwrap_or("null"), m.text);
    relevant.map(text).collect::<Vec<_>>().join(", ")
}
