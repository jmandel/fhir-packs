//! `ProfilePathProcessor`: walks the base's snapshot, matching the differential against it, and
//! builds the new snapshot. Where the differential goes deeper than the base, the walk continues in
//! the definition of the element's type.

use super::constrain::{
    check_extension_text, fill_from_base, mark_extensions, remove_uninherited, update_base,
    update_slicing,
};
use super::element::*;
use super::engine::{profile_element, Engine, PROFILE_ELEMENT};
use super::mappings::Mappings;
use super::sort::no_path;
use super::{type_root, Found, Message};
use crate::chain::try_chain;
use crate::definitions::{working_code, ElementDefinition, SdKind, SlicingRules, StructureDefinition};
use crate::json::Node;
use crate::message::Severity;
use crate::msg;
use crate::resolution::Rule;
use crate::terminology::java::split;
use crate::tree;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const TYPE_PROFILE_CONSTRAINTS: &str =
    "http://hl7.org/fhir/tools/StructureDefinition/type-profile-constraints";
const IMPLIED_TYPE_SLICE: &str =
    "http://hl7.org/fhir/tools/StructureDefinition/implied-type-slice";

type Elements = Arc<Vec<Arc<ElementDefinition>>>;
type Differential = Rc<RefCell<Vec<El>>>;
type Result<T> = std::result::Result<T, String>;

/// What stays the same while one structure is processed.
pub struct Job<'a, 's, 'c> {
    pub engine: &'a Engine<'s, 'c>,
    pub derived: &'a Arc<StructureDefinition>,
    pub result: &'a Rc<RefCell<Vec<El>>>,
    pub url: &'a str,
    pub mappings: &'a Mappings,
    /// How many elements of the result are known to have a minimum with a value, or none.
    pub checked: Cell<usize>,
}

/// The slicing that the elements being processed are part of.
#[derive(Clone, Default)]
struct Slicing {
    /// The slicer has been dealt with, so elements are to be taken as they are.
    done: bool,
    slicer: Option<El>,
    path: Option<String>,
    slices: usize,
}

fn keep_only_type(slicer: &El, wanted: &str) -> Result<()> {
    let types = slicer.types();
    if types.iter().any(|t| code(t).is_empty()) {
        return Err(null_result("String.equals(Object)", "ElementDefinition$TypeRefComponent.getCode()"));
    }
    slicer.set_types(types.into_iter().filter(|t| code(t) == wanted).collect());
    Ok(())
}

impl Slicing {
    fn done(slicer: Option<El>, path: Option<&str>, slices: usize) -> Slicing {
        Slicing { done: true, slicer, path: path.map(str::to_string), slices }
    }

    fn is_closed(&self) -> bool {
        self.slicer.as_ref().is_some_and(|s| {
            s.node().get("slicing").is_some_and(|s| s.str_at("rules") == Some("closed"))
        })
    }
}

/// The part of the base and the differential in view, and how their paths relate to the result's.
#[derive(Clone)]
struct Scope {
    differential: Differential,
    /// Last indexes to process, or less than the cursor for none.
    base_limit: usize,
    diff_limit: isize,
    web_url: Option<String>,
    profile_name: String,
    /// Paths in the base start with the type; these replace that in the differential and result.
    source_path: Option<String>,
    target_path: Option<String>,
    /// Paths of the elements whose content references are being followed.
    redirects: Vec<String>,
    source_sd: Arc<StructureDefinition>,
    slicing: Slicing,
}

/// Where the walk is.
struct Cursor {
    sd: Arc<StructureDefinition>,
    base: Elements,
    base_at: usize,
    diff_at: usize,
    context: String,
    result_base: Option<String>,
}

impl Cursor {
    fn at(&self, base_at: usize, diff_at: usize) -> Cursor {
        self.moved_to(self.sd.clone(), self.base.clone(), base_at, diff_at)
    }

    fn moved_to(
        &self,
        sd: Arc<StructureDefinition>,
        base: Elements,
        base_at: usize,
        diff_at: usize,
    ) -> Cursor {
        let (context, result_base) = (self.context.clone(), self.result_base.clone());
        Cursor { sd, base, base_at, diff_at, context, result_base }
    }

    /// The path that all results have to start with. In a base whose root has slices Java compares with it before there is one.
    fn known_base(&self) -> Result<&str> {
        // JAVA-BUG(null-pointer-as-message): the path of the result is not known yet when the base has slices at its root.
        // Right would be to say that these are not allowed.
        self.result_base.as_deref().ok_or_else(|| "Cannot invoke \"String.length()\" because \"prefix\" is null".into())
    }
}

/// A slice of a choice element: the differential element and the type it is for.
struct TypeSlice {
    el: El,
    type_name: Option<String>,
}

/// An inherited slice of a choice element.
struct BaseTypeSlice {
    definition: Arc<ElementDefinition>,
    type_name: Option<String>,
    start: usize,
    end: usize,
    handled: bool,
}

/// The element that slices are made from.
struct Template {
    sd: Arc<StructureDefinition>,
    element: Arc<ElementDefinition>,
}

/// How much of the root of each type profile was merged, by URL.
type Merges = HashMap<String, &'static str>;

pub fn process(
    job: &Job,
    base: &Arc<StructureDefinition>,
    start: Elements,
    differential: &Differential,
    web_url: Option<&str>,
) -> Result<()> {
    let scope = Scope {
        differential: differential.clone(),
        base_limit: start.len().saturating_sub(1),
        diff_limit: differential.borrow().len() as isize - 1,
        web_url: web_url.map(str::to_string),
        profile_name: job.derived.present(),
        source_path: None,
        target_path: None,
        redirects: Vec::new(),
        source_sd: base.clone(),
        slicing: Slicing::default(),
    };
    let mut cursor = Cursor {
        sd: base.clone(),
        base: start,
        base_at: 0,
        diff_at: 0,
        context: base.url.clone(),
        result_base: None,
    };
    Processor { job, scope }.run(&mut cursor, None)?;
    Ok(())
}

struct Processor<'j, 'a, 's, 'c> {
    job: &'j Job<'a, 's, 'c>,
    scope: Scope,
}

fn end_of(base: &[Arc<ElementDefinition>], at: usize) -> Result<usize> {
    let path = &base[at].path;
    let mut end = at;
    while let Some(next) = base.get(end + 1) {
        if !next.has_path() {
            return Err(no_path("startsWith(String)"));
        }
        if !is_child(&next.path, path) {
            break;
        }
        end += 1;
    }
    Ok(end)
}

/// The code of the first type. Java does not expect one without.
fn first_code(element: &ElementDefinition) -> Result<Option<&str>> {
    let Some(first) = element.types.first() else { return Ok(None) };
    if first.source.str_at("code").is_none() {
        let of = "org.hl7.fhir.model.core.ElementDefinition$TypeRefComponent.getCode()";
        return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{of}\" is null"));
    }
    Ok(Some(&first.raw_code))
}

/// Whether an element's content is spelled out after it.
fn has_children(base: &[Arc<ElementDefinition>], at: usize) -> Result<bool> {
    match base.get(at + 1) {
        Some(next) if !next.has_path() => Err("Cannot invoke \"String.startsWith(String)\" because \"sub\" is null".into()),
        next => Ok(next.is_some_and(|next| starts_within(&next.path, &base[at].path))),
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a == b
        || stem(a).is_some_and(|s| b.starts_with(s))
        || stem(b).is_some_and(|s| a.starts_with(s))
}

/// Whether paths agree, with choice elements in either matching their type-specific names.
fn paths_match(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (split(a, '.'), split(b, '.'));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| same_name(a, b))
}

fn type_node(code: &str) -> Node {
    tree::with(&[("code", tree::string(code))])
}

fn is_implicit_slicing(el: &El, path: &str) -> bool {
    let own = el.path();
    own != path && stem(path).is_some_and(|s| own.starts_with(s))
}

fn unsliced_id(id: &str) -> String {
    let parts = split(id, '.').into_iter().map(|p| p.split(':').next().unwrap_or(p));
    parts.collect::<Vec<_>>().join(".")
}

/// `phone` for `phone`, `phone/work` and `phone/work/mobile`.
fn slice_group(name: &str) -> &str {
    name.split('/').next().unwrap_or(name)
}

fn same_sd(a: &Arc<StructureDefinition>, b: &Arc<StructureDefinition>) -> bool {
    Arc::ptr_eq(a, b) || (a.url == b.url && a.version == b.version)
}

/// Whether the base goes into the element before the cursor.
fn base_walks_in(cursor: &Cursor) -> Result<bool> {
    let Some(next) = cursor.base.get(cursor.base_at).filter(|_| cursor.base_at > 0) else { return Ok(false) };
    if !next.has_path() {
        return Err("Cannot invoke \"String.startsWith(String)\" because \"path\" is null".into());
    }
    Ok(is_child(&next.path, &cursor.base[cursor.base_at - 1].path))
}

fn is_data_type_profile(sd: &StructureDefinition) -> bool {
    matches!(sd.kind, SdKind::Complex | SdKind::Primitive)
        && sd.constraint
        && sd.type_name != "Extension"
}

impl<'j, 'a, 's, 'c> Processor<'j, 'a, 's, 'c> {
    fn engine(&self) -> &'a Engine<'s, 'c> {
        self.job.engine
    }

    /// The same work in another scope.
    fn with(&self, change: impl FnOnce(&mut Scope)) -> Processor<'j, 'a, 's, 'c> {
        let mut scope = self.scope.clone();
        change(&mut scope);
        Processor { job: self.job, scope }
    }

    fn diff_len(&self) -> usize {
        self.scope.differential.borrow().len()
    }

    fn diff(&self, at: usize) -> Option<El> {
        self.scope.differential.borrow().get(at).cloned()
    }

    /// The path of an element of the differential that Java asks for without looking whether there is one.
    fn stated_path_at(&self, at: usize) -> Result<String> {
        let missing = || format!("Index {at} out of bounds for length {}", self.diff_len());
        self.diff(at).map(|e| e.path()).ok_or_else(missing)
    }

    fn diff_path(&self, at: usize) -> String {
        self.diff(at).map(|e| e.path()).unwrap_or_default()
    }

    fn diff_index(&self, el: &El) -> usize {
        let index = self.scope.differential.borrow().iter().position(|e| Rc::ptr_eq(e, el));
        index.expect("matched elements are in the differential")
    }

    fn diff_location(&self, el: &El) -> String {
        format!("StructureDefinition.differential.element[{}]", self.diff_index(el))
    }

    fn end_of_diff(&self, at: usize) -> usize {
        let path = self.diff_path(at);
        let elements = self.scope.differential.borrow();
        let below = elements.iter().skip(at + 1).take_while(|e| is_child(&e.path(), &path));
        at + below.count()
    }

    /// The first index at or after `at` that is not inside the element at `path`.
    fn skip_diff_inside(&self, at: usize, path: &str) -> usize {
        let elements = self.scope.differential.borrow();
        let inside = elements.iter().skip(at).take_while(|e| starts_within(&e.path(), path));
        at + inside.count()
    }

    /// The path in the differential for a path in the base.
    fn source_path(&self, path: &str) -> String {
        let Some(context) = &self.scope.source_path else { return path.to_string() };
        let after_type = path.split_once('.').map_or(path, |(_, t)| t);
        match self.scope.redirects.last() {
            Some(redirect) => {
                let tail = match context.len() >= path.len() {
                    true => after_type,
                    false => &path[context.len() + 1..],
                };
                format!("{redirect}.{tail}")
            }
            None => format!("{context}.{after_type}"),
        }
    }

    /// The path in the result for a path in the base.
    fn target_path(&self, path: &str) -> String {
        let Some(context) = &self.scope.target_path else { return path.to_string() };
        let after_type = path.split_once('.').map_or(path, |(_, t)| t);
        let source = self.scope.source_path.as_deref().unwrap_or_default();
        let tail = match self.scope.redirects.is_empty() || source.len() >= path.len() {
            true => after_type,
            false => &path[source.len() + 1..],
        };
        format!("{context}.{tail}")
    }

    fn add(&self, el: &El) {
        self.job.result.borrow_mut().push(el.clone());
    }

    /// A copy of a base element, moved to its place in the result.
    fn copy(&self, base: &ElementDefinition) -> Result<El> {
        self.place(Element::from_definition(base))
    }

    fn place(&self, el: El) -> Result<El> {
        self.engine().update_urls(&el, self.job.url, self.scope.web_url.as_deref(), true)?;
        let path = self.target_path(&el.path());
        el.set_text("path", &path);
        Ok(el)
    }

    fn check_result_base(&self, cursor: &mut Cursor, el: &El) -> Result<()> {
        let path = el.path();
        let base = cursor.result_base.get_or_insert_with(|| path.clone());
        if path.starts_with(base.as_str()) { Ok(()) } else { Err(msg!("Adding_wrong_path")) }
    }

    /// What Java throws when it looks for the matches of an element without a path.
    fn no_path_to_match(&self) -> String {
        let (called, name) = match (&self.scope.source_path, self.scope.redirects.is_empty()) {
            (None, _) => ("split(String)", "path"),
            (Some(_), true) => ("indexOf(String)", "pathSimple"),
            (Some(_), false) => ("length()", "pathSimple"),
        };
        format!("Cannot invoke \"String.{called}\" because \"{name}\" is null")
    }

    /// Processes the base in scope. Returns the result for the first element, if the differential
    /// had one element for it. `slicer` applies to that element.
    fn run(&self, cursor: &mut Cursor, slicer: Option<&El>) -> Result<Option<El>> {
        let mut result = None;
        let mut first = true;
        while cursor.base_at <= self.scope.base_limit && cursor.base_at < cursor.base.len() {
            crate::budget::look();
            let current = cursor.base[cursor.base_at].clone();
            if !current.has_path() {
                return Err(self.no_path_to_match());
            }
            let path = self.source_path(&current.path);
            let matches = self.matches(&path, cursor.diff_at);
            let before = cursor.diff_at;
            let matched = matches.len();
            if current.slicing.is_none() || self.scope.slicing.path.as_deref() == Some(&path) {
                let slicer = slicer.filter(|_| first);
                let el = self.unsliced(cursor, &current, &path, matches, slicer, first)?;
                result = result.or(el);
            } else {
                self.sliced(cursor, &current, &path, matches)?;
            }
            // Elements that were matched are used, even if handling them did not say so.
            if cursor.diff_at == before {
                cursor.diff_at += matched;
            }
            first = false;
        }
        self.check_minimums()?;
        Ok(result)
    }

    /// Java looks at all elements that it has so far. What has been looked at does not change. The text for its log
    /// (`check_text_for_log`) stops before, unless the element came from the definition of a type.
    fn check_minimums(&self) -> Result<()> {
        let result = self.job.result.borrow();
        if result[self.job.checked.get().min(result.len())..].iter().any(|e| lacks_minimum(&e.node())) {
            return Err(msg!("null_min").into());
        }
        self.job.checked.set(result.len());
        Ok(())
    }

    /// Differential elements in scope for a path.
    fn matches(&self, path: &str, from: usize) -> Vec<El> {
        let elements = self.scope.differential.borrow();
        let count = (self.scope.diff_limit + 1 - from as isize).max(0) as usize;
        let in_scope = elements.iter().skip(from).take(count);
        in_scope.filter(|e| paths_match(path, &e.path())).cloned().collect()
    }

    /// Whether the differential goes into an element at the start of a range.
    fn walks_into(&self, path: &str, from: usize, allow_slices: bool) -> bool {
        let elements = self.scope.differential.borrow();
        let last = self.scope.diff_limit.min(elements.len() as isize - 1);
        for i in from as isize..=last {
            crate::budget::look();
            let el = &elements[i as usize];
            let own = el.path();
            if !allow_slices && own == path && el.has_slice_name() {
                return false;
            }
            if starts_within(&own, path) {
                return true;
            }
            if i > from as isize && (!allow_slices || !own.starts_with(path)) {
                return false;
            }
        }
        false
    }

    fn unsliced(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        matches: Vec<El>,
        slicer: Option<&El>,
        first: bool,
    ) -> Result<Option<El>> {
        if matches.is_empty() {
            self.unmentioned(cursor, current, path)?;
            return Ok(None);
        }
        if self.is_single_match(&matches, path, self.scope.slicing.done && first) {
            return self.constrained(cursor, current, path, &matches[0], slicer).map(Some);
        }
        if let Some(types) = self.type_slices(&matches, path)? {
            self.newly_sliced_by_type(cursor, path, matches, types)?;
        } else {
            self.newly_sliced(cursor, current, path, matches)?;
        }
        Ok(None)
    }

    fn is_single_match(&self, matches: &[El], path: &str, slicing_done: bool) -> bool {
        let [only] = matches else { return false };
        slicing_done
            || (!is_implicit_slicing(only, path)
                && !only.has_slicing()
                && !(is_extension_path(&only.path()) && only.has_slice_name()))
    }

    /// If the differential's elements constrain the types of a choice element: the type of each.
    fn type_slices(&self, matches: &[El], path: &str) -> Result<Option<Vec<TypeSlice>>> {
        if stem(&matches[0].path()).is_none() && stem(path).is_none() {
            return Ok(None);
        }
        let engine = self.engine();
        let own = tail(path);
        // Java cuts three characters off the name even if it is not a choice.
        let name = own.get(..own.len().saturating_sub(3)).unwrap_or_default();
        // An empty name is that of no type. A missing one is another thing for Java, see `definitions-without-a-type`.
        let known = |s: &str| -> Result<Option<String>> {
            if s.is_empty() {
                return Ok(None);
            }
            if engine.is_data_type(s)? {
                return Ok(Some(s.to_string()));
            }
            let lower = uncapitalize(s);
            Ok(engine.is_primitive(&lower)?.then_some(lower))
        };
        let mut found = Vec::new();
        for el in matches {
            let el_path = el.path();
            let Some(suffix) = tail(&el_path).strip_prefix(name) else { return Ok(None) };
            let types = el.types();
            let is_unnamed_slice = el.has_slice_name() && el.slice_name().is_none();
            let type_name = match (el.slice_name(), types.as_slice()) {
                (None, [only]) if is_unnamed_slice => working_code(only).map(str::to_string),
                (None, []) if is_unnamed_slice => match known(suffix)? {
                    None => return Err(no_slice_name("startsWith(String)")),
                    found => found,
                },
                (None, _) if is_unnamed_slice => continue,
                (Some(_), [only]) => working_code(only).map(str::to_string),
                (Some(slice), []) => match known(suffix)? {
                    Some(t) => Some(t),
                    None => {
                        let from_name = slice.strip_prefix(name).unwrap_or(&slice);
                        let Some(t) = known(from_name)? else { continue };
                        Some(t)
                    }
                },
                (Some(_), _) => continue,
                (None, _) if suffix == "[x]" => None,
                (None, _) if suffix.is_empty() => continue,
                (None, _) => {
                    let t = if engine.is_data_type(suffix)? {
                        Some(suffix.to_string())
                    } else if engine.is_constrained_data_type(suffix)? {
                        let sd = engine.context().type_raw(suffix)?;
                        Some(sd.map_or("Quantity".into(), |sd| sd.type_name.clone()))
                    } else {
                        known(suffix)?
                    };
                    if t.is_none() {
                        continue;
                    }
                    t
                }
            };
            found.push(TypeSlice { el: el.clone(), type_name });
        }
        Ok(Some(found))
    }

    // The base is not sliced.

    /// The differential says nothing about this element, though it may about what is inside.
    fn unmentioned(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
    ) -> Result<()> {
        let engine = self.engine();
        let outcome = self.copy(current)?;
        update_base(&outcome, &current.source)?;
        {
            let mut node = outcome.edit();
            if node.get("constraint").is_some() {
                for c in tree::list_mut(&mut node, "constraint") {
                    if !tree::has(c, "source") {
                        tree::set_text(c, "source", &self.scope.source_sd.url);
                    }
                }
            }
        }
        remove_uninherited(&outcome);
        mark_extensions(&outcome, false, &cursor.sd.versioned_url());
        engine.add_obligations(&outcome);
        engine.update_urls(&outcome, self.job.url, self.scope.web_url.as_deref(), true)?;
        let result_path = outcome.path();
        if cursor.result_base.is_some() && !outcome.has_path() {
            return Err("Cannot invoke \"String.startsWith(String)\" because the return value of \"org.hl7.fhir.model.core.ElementDefinition.getPath()\" is null".into());
        }
        let base = cursor.result_base.get_or_insert_with(|| result_path.clone());
        if !result_path.starts_with(base.as_str()) {
            let id = "Adding_wrong_path__outcomegetPath___resultPathBase__";
            return Err(msg!(id, result_path, base.as_str()));
        }
        self.add(&outcome);
        if self.walks_into(path, cursor.diff_at, true) {
            self.walk_into_unmentioned(cursor, path, &outcome)?;
        }
        cursor.base_at += 1;
        Ok(())
    }

    fn walk_into_unmentioned(&self, cursor: &mut Cursor, path: &str, outcome: &El) -> Result<()> {
        let engine = self.engine();
        if has_children(&cursor.base, cursor.base_at)? {
            let last = end_of(&cursor.base, cursor.base_at)?;
            let mut inner = cursor.at(cursor.base_at + 1, cursor.diff_at);
            self.with(|s| {
                s.slicing = Slicing::default();
                s.base_limit = last;
            })
            .run(&mut inner, None)?;
            cursor.base_at = last;
            cursor.diff_at = inner.diff_at;
            return Ok(());
        }
        let types = outcome.types();
        let reference = stated_reference(&outcome.node());
        if types.is_empty() && reference.is_none() {
            let id = "_has_no_children__and_no_types_in_profile_";
            let at = self.diff_path(cursor.diff_at);
            return Err(msg!(id, path, at, &self.scope.profile_name));
        }
        if !starts_within(&self.diff_path(cursor.diff_at), path) {
            cursor.diff_at += 1;
        }
        let start = cursor.diff_at;
        cursor.diff_at = self.skip_diff_inside(start, path);
        self.check_walk_into_types(outcome, path, start, cursor.diff_at)?;
        if let Some(reference) = reference {
            return self.follow_reference(cursor, outcome, &reference?, path, start, None);
        }
        let found = match types.len() {
            1 => engine.profile_for_type(&types[0], self.job.derived)?,
            _ => engine.fetch_type("Element")?,
        };
        let Some(found) = found else {
            return Err(msg!("Unknown_type__at_", type_text(&types[0]), path));
        };
        cursor.context = found.sd.url.clone();
        let mut inner = self.cursor_in_type(cursor, &found, start);
        let target = outcome.path();
        self.with(|s| {
            s.base_limit = found.sd.elements_or_none().len().saturating_sub(1);
            s.diff_limit = cursor.diff_at as isize - 1;
            s.source_path = Some(path.to_string());
            s.target_path = Some(target);
            if !s.redirects.is_empty() {
                s.redirects.push(path.to_string());
            }
            s.slicing = Slicing::default();
        })
        .run(&mut inner, None)?;
        Ok(())
    }

    /// A cursor at the first child of a type's root.
    fn cursor_in_type(&self, cursor: &Cursor, found: &Found, diff_at: usize) -> Cursor {
        let mut inner =
            cursor.moved_to(found.sd.clone(), found.sd.elements_or_none().clone(), 1, diff_at);
        inner.context = found.sd.url.clone();
        inner
    }

    /// Continues in the content of the element that a content reference names. `stated` is the path
    /// of the differential element, if there is one for the element with the reference.
    fn follow_reference(
        &self,
        cursor: &mut Cursor,
        outcome: &El,
        reference: &str,
        path: &str,
        diff_at: usize,
        stated: Option<&str>,
    ) -> Result<()> {
        let Some(target) = self.resolve_reference(&cursor.base, reference)? else {
            return Err(msg!("Unable_to_resolve_reference_to_", reference));
        };
        let element = &target.element;
        replace_reference(outcome, element)?;
        let elsewhere = !same_sd(&target.sd, &self.scope.source_sd);
        if elsewhere && stated.is_none() {
            // Java fails here, and the profile has no snapshot.
            return Err("Index 0 out of bounds for length 0".into());
        }
        let target_path = stated.map_or_else(|| outcome.path(), str::to_string);
        let (sd, base) = match elsewhere {
            true => (target.sd.clone(), target.sd.elements_or_none().clone()),
            false => (cursor.sd.clone(), cursor.base.clone()),
        };
        let at = base.iter().position(|e| Arc::ptr_eq(e, element)).expect("found there");
        let mut inner = cursor.moved_to(sd, base.clone(), at + 1, diff_at);
        let base_limit = end_of(&base, at)?;
        self.with(|s| {
            s.base_limit = base_limit;
            s.diff_limit = cursor.diff_at as isize - 1;
            s.source_path = Some(element.path.clone());
            s.target_path = Some(target_path);
            s.redirects.push(path.to_string());
            if elsewhere {
                s.source_sd = target.sd.clone();
            }
            s.slicing = Slicing::default();
        })
        .run(&mut inner, None)?;
        Ok(())
    }

    fn resolve_reference(&self, base: &Elements, reference: &str) -> Result<Option<Template>> {
        let source = &self.scope.source_sd;
        let Some((url, id)) = reference.split_once('#') else { return Ok(None) };
        let mut found = Template { sd: source.clone(), element: base[0].clone() };
        let mut elements = base.clone();
        if !url.is_empty() && url != source.url {
            let Some(other) = self.engine().find_profile(reference, source)? else {
                return Ok(None);
            };
            elements = other.sd.elements_or_none().clone();
            found.sd = other.sd;
        }
        Ok(elements.iter().find(|e| !e.id.is_empty() && e.id == id).map(|e| {
            found.element = e.clone();
            found
        }))
    }

    /// Only extensions can be constrained inside an element that allows several types.
    fn check_walk_into_types(&self, outcome: &El, path: &str, start: usize, end: usize) -> Result<()> {
        let types = outcome.types();
        if types.len() < 2 || types.iter().all(|t| working(t) == "Reference") {
            return Ok(());
        }
        let in_extension = |own: &str| {
            let rest = own.strip_prefix(path).and_then(|r| r.strip_prefix('.')).or_else(|| {
                own.strip_prefix(stem(path)?)?.split_once('.').map(|(_, rest)| rest)
            });
            let name = rest.map(|r| r.split('.').next().unwrap_or(r));
            matches!(name, Some("extension" | "modifierExtension"))
        };
        let mut first = None;
        for i in start..end.min(self.diff_len()) {
            let el = self.diff(i).expect("in range");
            if !in_extension(&el.path()) {
                el.error_reported.set(true);
                first = first.or(Some(i));
            }
        }
        let Some(first) = first else { return Ok(()) };
        let id = "_has_children__and_multiple_types__in_profile_";
        let codes = type_code(&types);
        let text = msg!(id, path, self.diff_path(first), codes, &self.scope.profile_name);
        let at = format!("StructureDefinition.differential.element[{first}]");
        self.engine().report(Severity::Error, "structure", &at, text)
    }

    /// The differential has one element for this one.
    fn constrained(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        stated: &El,
        slicer: Option<&El>,
    ) -> Result<El> {
        let engine = self.engine();
        let types = stated.types();
        if let Some(t) = types.first().filter(|t| working(t) == "Reference") {
            let valid = current.types.iter().any(|b| b.raw_code == code(t) || b.code == code(t));
            if !valid {
                let id = "VALIDATION_VAL_ILLEGAL_TYPE_CONSTRAINT";
                return Err(msg!(id, self.job.derived.shown_url(), stated.path(), type_text(t), current.type_summary()));
            }
        }
        let mut merges = Merges::new();
        let template = self.template(current, stated, &types, &mut merges)?;
        let (template, template_url) = match template {
            Some((node, url)) => (fill_from_base(&node, &current.source)?, url),
            None => (current.source.clone(), cursor.sd.versioned_url()),
        };
        let outcome = Element::new(template);
        outcome.auto_added_slicing.set(current.auto_added_slicing);
        let outcome = self.place(outcome)?;
        update_base(&outcome, &current.source)?;
        if stated.has_slice_name() {
            self.ensure_slicing(stated, &self.copy(current)?);
            outcome.set_slice_name(stated.slice_name().as_deref());
            if stated.node().get("min").is_none() {
                let slicing = &self.scope.slicing;
                if !slicing.is_closed() && !current.has_slice_name() {
                    // Some published snapshots do not do this for the values of extensions.
                    if !path.ends_with("xtension.value[x]") {
                        outcome.set_min(0);
                    }
                } else if slicing.is_closed() && slicing.slices > 1 {
                    outcome.set_min(0);
                }
            }
        }
        mark_extensions(&outcome, false, &template_url);
        self.merge_type_profile(&outcome, stated, &current.source, "", &mut merges)?;
        if current.has_slice_name() && current.slice_name == stated.slice_name() {
            outcome.inherited_slice.set(true);
        }
        let (name, at) = (&self.scope.profile_name, self.diff_location(stated));
        let source = &self.scope.source_sd;
        engine.update_from_definition(self.job, &outcome, stated, name, source, &at, slicer.is_some())?;
        outcome.inherited_slice.set(false);
        mark_type_profiles(&outcome, &current.source, &merges);
        if let Some(slicer) = slicer {
            if outcome.max_as_int()? > slicer.max_as_int()? {
                tree::copy_element(&slicer.node(), &mut outcome.edit(), "max");
            }
        }
        outcome.remove("slicing");
        self.check_result_base(cursor, &outcome)?;
        self.add(&outcome);
        cursor.base_at += 1;
        cursor.diff_at = self.diff_index(stated) + 1;
        self.walk_into_constrained(cursor, path, stated, &outcome)?;
        Ok(outcome)
    }

    /// What to make the element from, if not the base element: the slice it reslices, or the root
    /// of the extension or resource profile it is given.
    fn template(
        &self,
        current: &Arc<ElementDefinition>,
        stated: &El,
        types: &[Node],
        merges: &mut Merges,
    ) -> Result<Option<(Node, String)>> {
        let engine = self.engine();
        let id = stated.id().unwrap_or_default();
        let last = tail(&id);
        if last.contains('/') {
            let resliced = self.resliced_element(&id, last)?;
            let url = self.scope.source_sd.versioned_url();
            return Ok(resliced.map(|r| (r.node().clone(), url)));
        }
        let [only] = types else { return Ok(None) };
        let Some(profile) = first_profile(only).filter(|_| working(only) != "Reference") else {
            return Ok(None);
        };
        let url = profile.text().unwrap_or_default();
        // Java looks at the first type of the base, also if there is none.
        let Some(first) = current.types.first() else { return Err("Index 0 out of bounds for length 0".into()) };
        let base_profile = first.profiles.first();
        if base_profile.is_some_and(|p| p == url) {
            return Ok(None);
        }
        let mut found = engine.fetch_stated(&profile)?;
        if found.is_none() {
            found = engine.cross_version_extension(url)?;
        }
        let Some(found) = found else { return Ok(None) };
        let sd = &found.sd;
        let element_id = profile_element(&profile)?;
        if !found.partial && !self.is_matching_type(sd, types, element_id)? {
            let id = "Validation_VAL_Profile_WrongType2";
            let (at, wanted) = (stated.path(), Some(working(only)).filter(|c| !c.is_empty()).unwrap_or("null"));
            return Err(msg!(id, sd.shown_url(), at, sd.shown_type(), url, wanted));
        }
        if found.partial && sd.lacks_snapshot() {
            let id = "Attempt_to_use_a_snapshot_on_profile__as__before_it_is_generated";
            return Err(msg!(id, sd.shown_url(), "Source for first element"));
        }
        let found = engine.with_snapshot(found)?;
        let sd = &found.sd;
        let summary = current.type_summary();
        let replaces = matches!(summary.as_str(), "Extension" | "Resource");
        let mut root = match element_id {
            None if profile.extension(PROFILE_ELEMENT).is_some() => {
                return Err("Cannot invoke \"String.equals(Object)\" because \"eid\" is null".into());
            }
            Some(id) => match sd.element_by_id(id) {
                Some(e) => e.source.clone(),
                None if !found.partial && replaces => {
                    return Err(msg!("Unable_to_find_element__in_", id, url));
                }
                None => return Ok(None),
            },
            None => sd.elements_or_none()[0].source.clone(),
        };
        if element_id.is_none() && root.str_at("path").is_none() {
            return Err(null_result("String.contains(java.lang.CharSequence)", "ElementDefinition.getPath()"));
        }
        if element_id.is_none() && !path(&root).contains('.') && sd.kind == SdKind::Resource {
            // %resource means something else where the resource is inside another. The validator
            // applies these constraints to the resource itself.
            tree::remove(&mut root, "constraint");
        }
        if !replaces {
            return Ok(None);
        }
        if sd.kind == SdKind::Resource {
            merges.insert(without_version(url).to_string(), "partial");
        }
        tree::set_text(&mut root, "path", &current.path);
        tree::remove_element(&mut root, "sliceName");
        if code(only) != "Extension" {
            for name in ["min", "max"] {
                tree::copy_element(&current.source, &mut root, name);
            }
        }
        Ok(Some((root, sd.versioned_url())))
    }

    /// The slice that a reslice such as `phone/work` is made from.
    fn resliced_element(&self, id: &str, last: &str) -> Result<Option<El>> {
        let source = &self.scope.source_sd;
        let results = self.job.result.borrow().clone();
        self.engine().set_ids(&results, self.job.derived.shown_url(), source)?;
        let parent = last.split('/').next().unwrap_or(last);
        let wanted = format!("{}{parent}", &id[..id.len() - last.len()]);
        Ok(results.into_iter().find(|e| e.id().as_deref() == Some(&wanted)))
    }

    fn is_matching_type(
        &self,
        sd: &Arc<StructureDefinition>,
        types: &[Node],
        inner: Option<&str>,
    ) -> Result<bool> {
        for sd in try_chain(Some(sd.clone()), |sd| self.engine().raw_base_of(sd)) {
            let sd = sd?;
            for t in types {
                let is_core = sd.url.starts_with("http://hl7.org/fhir/StructureDefinition");
                if is_core && sd.type_name == code(t) {
                    return Ok(true);
                }
                match inner {
                    None if sd.url == code(t) => return Ok(true),
                    Some(id) => {
                        if let Some(e) = sd.elements_or_none().iter().rev().find(|e| e.id == id) {
                            let same = |b: &crate::definitions::TypeRef| types.iter().any(|t| code(t) == b.raw_code);
                            return Ok(e.types.iter().any(same));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(false)
    }

    /// A slice may be stated without the element that is sliced. Extensions and types have only one
    /// way to be sliced, so it can be added.
    fn ensure_slicing(&self, stated: &El, template: &El) {
        let path = stated.path();
        {
            let results = self.job.result.borrow();
            for el in results.iter().rev() {
                let own = el.path();
                let sliced = el.has_slicing() || el.has_slice_name() || stem(&own).is_some();
                if paths_match(&own, &path) && sliced {
                    return;
                }
                if depth(&own) < depth(&path) {
                    break;
                }
            }
        }
        let own = template.path();
        let slicing = if own.ends_with(".extension") {
            make_slicing("value", "url", "open")
        } else if stem(&own).is_some()
            && !template.has_slice_name()
            && !template.has_slicing()
            && !stated.types().is_empty()
        {
            make_slicing("type", "$this", "closed")
        } else {
            return;
        };
        tree::set(&mut template.edit(), "slicing", slicing);
        self.add(template);
    }

    /// Continues inside an element that was just constrained, if the differential does.
    fn walk_into_constrained(
        &self,
        cursor: &mut Cursor,
        path: &str,
        stated: &El,
        outcome: &El,
    ) -> Result<()> {
        let engine = self.engine();
        let (stated_path, outcome_path) = (stated.path(), outcome.path());
        let reference = stated_reference(&outcome.node());
        let types = outcome.types();
        if self.scope.diff_limit < cursor.diff_at as isize || !outcome_path.contains('.') {
            return Ok(());
        }
        // Java asks first whether all are data types. That changes nothing, but fails for a name that several definitions have.
        for t in types.iter().map(working) {
            if !engine.is_data_type(t)? && !engine.is_primitive(t)? {
                break;
            }
        }
        let is_known = !types.is_empty() && !types.iter().any(|t| working(t) == "Resource");
        if reference.is_none() && !is_known {
            return Ok(());
        }
        if !starts_within(&self.diff_path(cursor.diff_at), &stated_path) || base_walks_in(cursor)? {
            return Ok(());
        }
        if types.len() > 1 && stem(&outcome_path).is_some() && stem(&stated_path).is_none() {
            // The name in the differential gives the type.
            let name = tail(&outcome_path);
            let suffix = tail(&stated_path).get(name.len() - 3..).unwrap_or_default();
            let lower = uncapitalize(suffix);
            let type_name = if engine.is_primitive(&lower)? { lower } else { suffix.to_string() };
            let mut kept: Vec<Node> =
                types.iter().filter(|t| working(t) == type_name).cloned().collect();
            if kept.is_empty() {
                kept.push(type_node(&type_name));
            }
            outcome.set_types(kept);
        }
        let start = cursor.diff_at;
        let end = self.skip_diff_inside(start, &stated_path);
        cursor.diff_at = end.min((self.scope.diff_limit + 1) as usize);
        self.check_walk_into_types(outcome, &stated_path, start, cursor.diff_at)?;
        if let Some(reference) = reference {
            let from = start - 1;
            let target = Some(stated_path.as_str());
            return self.follow_reference(cursor, outcome, &reference?, path, from, target);
        }
        let types = outcome.types();
        let same_code = types.iter().all(|t| code(t) == code(&types[0]));
        let found = if !same_code {
            engine.fetch_type("Element")?
        } else if profiles(&types[0]).len() > 1 {
            engine.fetch_type(working(&types[0]))?
        } else {
            engine.profile_for_type(&types[0], self.job.derived)?
        };
        let Some(found) = found else {
            return Err(self.unknown_type(&stated_path, cursor.diff_at, &types));
        };
        cursor.context = found.sd.url.clone();
        let mut inner = self.cursor_in_type(cursor, &found, start);
        self.with(|s| {
            s.base_limit = found.sd.elements_or_none().len().saturating_sub(1);
            s.diff_limit = cursor.diff_at as isize - 1;
            s.profile_name += &path_tail(stated);
            s.source_path = Some(stated_path);
            s.target_path = Some(outcome_path);
            s.redirects.clear();
            s.slicing = Slicing::default();
        })
        .run(&mut inner, None)?;
        Ok(())
    }

    fn unknown_type(&self, path: &str, diff_at: usize, types: &[Node]) -> String {
        let id = "_has_children__for_type__in_profile__but_cant_find_type";
        let inside = match self.stated_path_at(diff_at) {
            Ok(path) => path,
            Err(missing) => return missing,
        };
        msg!(id, path, inside, type_code(types), &self.scope.profile_name)
    }

    // Constraints on the root of a type's profile.

    /// The profile of a data type that the differential adds, whose root applies to the element.
    fn type_profile(&self, stated: &El, base: &Node) -> Result<Option<Found>> {
        let types = stated.types();
        let [only] = types.as_slice() else { return Ok(None) };
        let profiles = profiles(only);
        let [profile] = profiles.as_slice() else { return Ok(None) };
        let url = profile.text().unwrap_or_default();
        if profile.extension(PROFILE_ELEMENT).is_some() || inherited_profile(base, url).is_some() {
            return Ok(None);
        }
        let found = self.engine().fetch_stated(profile)?.filter(|f| is_data_type_profile(&f.sd));
        let Some(found) = found else { return Ok(None) };
        let found = self.engine().with_snapshot(found)?;
        Ok(Some(found).filter(|f| !f.sd.lacks_snapshot()))
    }

    fn merge_type_profile(
        &self,
        outcome: &El,
        stated: &El,
        base: &Node,
        suffix: &str,
        merges: &mut Merges,
    ) -> Result<()> {
        let engine = self.engine();
        let Some(profile) = self.type_profile(stated, base)? else { return Ok(()) };
        let core = engine.fetch_type(&profile.sd.type_name)?;
        let before = outcome.node().clone();
        let at = format!("{}.{}{suffix}", self.scope.profile_name, outcome.path());
        let core = core.as_ref().map(|c| c.sd.as_ref());
        let merged =
            type_root::merge(engine.context(), &mut outcome.edit(), &profile.sd, core, &at, engine.session.given.is_some())?;
        let status = if !merged.messages.is_empty() {
            "partial"
        } else if merged.complete {
            "full"
        } else if tree::same(&before, &outcome.node()) {
            "none"
        } else {
            "partial"
        };
        for message in merged.messages {
            engine.push(message)?;
        }
        merges.insert(without_version(&profile.sd.url).to_string(), status);
        Ok(())
    }

    // The differential introduces slicing.

    fn newly_sliced(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        matches: Vec<El>,
    ) -> Result<()> {
        let first = &matches[0];
        let Some(max) = current.max.as_deref() else {
            return Err(null_result("String.equals(Object)", "StringType.getValue()"));
        };
        let repeats = !matches!(max, "0" | "1");
        let to_one = first.has_slicing() && first.max().as_deref() == Some("1");
        if !repeats && !to_one && !is_type_slicing(&first.node()) {
            let id = "Attempt_to_a_slice_an_element_that_does_not_repeat__from__in_";
            let names: Vec<String> = matches.iter().filter_map(|m| m.slice_name()).collect();
            let at = &current.path;
            // Not an absent id if it is empty.
            let own = first.node().str_at("id").map(str::to_string);
            return Err(msg!(id, at, at, &cursor.context, own, names.join(", ")));
        }
        if !first.has_slicing() && !is_extension_path(&current.path) {
            let id = "Differential_does_not_have_a_slice__b_of_____in_profile_";
            let (b, bl) = (cursor.base_at, self.scope.base_limit);
            let (d, dl) = (cursor.diff_at, self.scope.diff_limit as i32);
            return Err(msg!(id, &current.path, b, bl, d, dl, self.job.derived.shown_url(), path));
        }
        let base_end = end_of(&cursor.base, cursor.base_at)?;
        let mut start = 0;
        let has_default_content = matches.len() > 1
            && first.has_slicing()
            && (base_end > cursor.base_at || self.diff_index(&matches[1]) > self.diff_index(first) + 1);
        let slicer = if has_default_content {
            let diff_at = self.diff_index(first);
            let mut inner = cursor.at(cursor.base_at, diff_at);
            let el = self
                .with(|s| {
                    s.base_limit = base_end;
                    s.diff_limit = self.end_of_diff(diff_at) as isize;
                    s.profile_name += &path_tail(first);
                    s.slicing = Slicing::done(None, None, 0);
                })
                .run(&mut inner, None)?;
            let Some(el) = el else { return Err(msg!("Did_not_find_single_slice_", first.path())) };
            tree::copy_element(&first.node(), &mut el.edit(), "slicing");
            el.remove("id");
            start = 1;
            el
        } else {
            let outcome = self.copy(current)?;
            update_base(&outcome, &current.source)?;
            if first.has_slicing() {
                tree::copy_element(&first.node(), &mut outcome.edit(), "slicing");
                self.check_restated_slicing(&matches)?;
            } else {
                let slicing = make_slicing("value", "url", "open");
                tree::set(&mut outcome.edit(), "slicing", slicing);
                outcome.auto_added_slicing.set(true);
            }
            let base = cursor.result_base.as_deref().unwrap_or_default();
            if !outcome.path().starts_with(base) {
                return Err(msg!("Adding_wrong_path"));
            }
            self.add(&outcome);
            outcome.remove("id");
            if !first.has_slice_name() {
                start = 1 + self.constrain_slicer(cursor, current, path, &matches, &outcome)?;
            } else {
                check_extension_text(&outcome);
            }
            outcome
        };
        let mut diff_end = cursor.diff_at;
        for stated in matches.iter().skip(start) {
            let diff_at = self.diff_index(stated);
            diff_end = self.end_of_diff(diff_at);
            let mut inner = cursor.at(cursor.base_at, diff_at);
            self.with(|s| {
                s.base_limit = base_end;
                s.diff_limit = diff_end as isize;
                s.profile_name += &path_tail(stated);
                s.slicing = Slicing::done(Some(slicer.clone()), None, matches.len() - 1);
            })
            .run(&mut inner, Some(&slicer))?;
            if is_extension_path(&current.path) {
                self.check_new_extension(stated, &stated.types())?;
            }
        }
        cursor.base_at = base_end + 1;
        cursor.diff_at = diff_end + 1;
        Ok(())
    }

    /// Slices may repeat the slicing, but not change it.
    fn check_restated_slicing(&self, matches: &[El]) -> Result<()> {
        let slicing = |el: &El| el.node().get("slicing").cloned();
        let print = |s: &Node| {
            let is_there = |n: &Node, name: &str| n.get(name).is_some() || tree::extra(n, name).is_some();
            let ordered = match s.get("ordered").and_then(Node::as_bool) {
                Some(true) => "ordered",
                _ if is_there(s, "ordered") => "unordered",
                _ => "??",
            };
            // An element without a value is there, and has no text. An empty one is one for a string, and not for a code.
            let part = |n: &Node, name: &str| match n.str_at(name).filter(|text| !text.is_empty() || name == "path") {
                Some(text) => text.to_string(),
                None if is_there(n, name) => super::NULL.into(),
                None => "??".into(),
            };
            let discriminators = s.list("discriminator").iter();
            let discriminators: Vec<String> =
                discriminators.map(|d| format!("{}={}", part(d, "type"), part(d, "path"))).collect();
            format!("{ordered}/{} [{}]", part(s, "rules"), discriminators.join(", "))
        };
        let first = slicing(&matches[0]).expect("checked by the caller");
        for other in &matches[1..] {
            let Some(own) = slicing(other).filter(|s| !tree::is_empty(s)) else { continue };
            let agrees = |name: &str| !tree::has(&own, name) || tree::same_element(&first, &own, name, false);
            let same = agrees("ordered")
                && agrees("rules")
                && tree::same_element(&first, &own, "discriminator", false);
            let (a, b) = (matches[0].id(), other.id());
            let (severity, text) = match same {
                true => (Severity::Information, msg!("SLICING_RESTATED_REDUNDANTLY", a, print(&first), b)),
                false => {
                    let id = "ATTEMPT_TO_CHANGE_SLICING";
                    (Severity::Error, msg!(id, a, print(&first), b, print(&own)))
                }
            };
            self.note(severity, &matches[0].path(), text, true);
        }
        Ok(())
    }

    /// Records a message without stopping, whatever the options.
    fn note(&self, severity: Severity, location: &str, text: String, in_its_name: bool) {
        let location = Some(location.to_string());
        let message = Message { severity, code: "business-rule", location, text, ignorable: false, in_its_name };
        self.engine().push_only(message);
    }

    /// Applies what the differential says about a sliced element itself. Returns how many matches
    /// were used up by content it states for the element.
    fn constrain_slicer(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        matches: &[El],
        outcome: &El,
    ) -> Result<usize> {
        let engine = self.engine();
        let stated = &matches[0];
        let mut merges = Merges::new();
        self.merge_type_profile(outcome, stated, &current.source, "", &mut merges)?;
        let (name, at) = (&self.scope.profile_name, self.diff_location(stated));
        let source = &self.scope.source_sd;
        engine.update_from_definition(self.job, outcome, stated, name, source, &at, false)?;
        mark_type_profiles(outcome, &current.source, &merges);
        let reference = outcome.has("contentReference");
        if !reference && !outcome.has("type") && outcome.path().contains('.') {
            return Err(msg!("Not_done_yet"));
        }
        if self.walks_into(path, cursor.diff_at, false) {
            if has_children(&cursor.base, cursor.base_at)? {
                let at = &current.path;
                return Err(match cursor.diff_at {
                    0 => format!("Error: The profile has slicing at the root ('{at}'), which is illegal"),
                    _ => engine.session.fatal(format!("This situation is not yet handled (constrain slicing to 1..1 and fix base slice for inline structure - please report issue to grahame@fhir.org along with a test case that reproduces this error (@ {path} | {at})")),
                });
            }
            let found = self.type_for_element(cursor.diff_at, matches, outcome)?;
            cursor.context = found.sd.url.clone();
            let start = cursor.diff_at + 1;
            cursor.diff_at = self.skip_diff_inside(start, path) - 1;
            let mut inner = self.cursor_in_type(cursor, &found, start);
            let target = outcome.path();
            self.with(|s| {
                s.base_limit = found.sd.elements_or_none().len().saturating_sub(1);
                s.diff_limit = cursor.diff_at as isize;
                s.source_path = Some(path.to_string());
                s.target_path = Some(target);
                s.slicing = Slicing::default();
            })
            .run(&mut inner, Some(outcome))?;
            // Java goes on with the index of the content as if it were that of a match.
            return Ok(start);
        }
        if tree::has(&current.source, "contentReference") && !has_children(&cursor.base, cursor.base_at)? {
            // JAVA-BUG(property-without-a-value): only an id or extensions in place of the reference. Right would be to take it for none.
            let absent = || null_result("String.indexOf(String)", "ElementDefinition.getContentReference()");
            self.copy_referenced_content(cursor, current, current.content_reference.as_deref().ok_or_else(absent)?)?;
        }
        Ok(0)
    }

    fn copy_referenced_content(&self, cursor: &Cursor, current: &ElementDefinition, reference: &str) -> Result<()> {
        let id = reference.split_once('#').map_or(reference, |(_, id)| id);
        let earlier = &cursor.base[..cursor.base_at];
        let target = earlier.iter().rposition(|e| e.path == id && !e.has_slice_name());
        let Some(target) = target else {
            return Err(format!("Index -1 out of bounds for length {}", cursor.base.len()));
        };
        let path = &cursor.base[target].path;
        let content = cursor.base[target + 1..].iter();
        for source in content.take_while(|e| is_child(&e.path, path) && !e.has_slice_name()) {
            let el = Element::from_definition(source);
            el.remove("id");
            el.set_text("path", &source.path.replace(id, &current.path));
            let el = self.place(el)?;
            update_base(&el, &source.source)?;
            mark_extensions(&el, false, &cursor.sd.versioned_url());
            self.add(&el);
        }
        Ok(())
    }

    fn type_for_element(&self, diff_at: usize, matches: &[El], outcome: &El) -> Result<Found> {
        let types = outcome.types();
        let name = &self.scope.profile_name;
        let inside = self.diff_path(diff_at);
        // Each of these messages names the first match. A base that has a slicing and no slices leads here without one.
        let at = || matches.first().map(|m| m.path()).ok_or("Index 0 out of bounds for length 0");
        if types.is_empty() {
            if outcome.has("contentReference") {
                let reference = text(&outcome.node(), "contentReference");
                let id = "UNABLE_TO_RESOLVE_CONTENT_REFERENCE_IN_THIS_CONTEXT";
                return Err(self.engine().session.fatal(msg!(id, reference, outcome.id(), outcome.path())));
            }
            return Err(msg!("_has_no_children__and_no_types_in_profile_", at()?, inside, name));
        }
        if types.len() > 1 && types.iter().any(|t| working(t) != "Reference") {
            let id = "_has_children__and_multiple_types__in_profile_";
            return Err(msg!(id, at()?, inside, type_code(&types), name));
        }
        let found = self.engine().profile_for_type(&types[0], self.job.derived)?;
        match found {
            Some(found) => Ok(found),
            None => Err(msg!("Unknown_type__at_", type_text(&types[0]), at()?)),
        }
    }

    /// An extension slice must say which extension it is, with a profile or by fixing the URL.
    fn check_new_extension(&self, slice: &El, types: &[Node]) -> Result<()> {
        if !slice.has_slice_name() {
            return Ok(());
        }
        let name = slice.slice_name().ok_or_else(|| no_slice_name("contains(java.lang.CharSequence)"))?;
        if name.contains('/') {
            return Ok(());
        }
        if types.iter().any(has_profile) {
            return Ok(());
        }
        let start = self.diff_index(slice);
        let url_path = format!("{}.url", slice.path());
        for i in start + 1..=self.end_of_diff(start) {
            let Some(el) = self.diff(i).filter(|e| e.path() == url_path) else { continue };
            let node = el.node();
            if ["fixed", "pattern"].iter().any(|n| tree::choice(&node, n).is_some()) {
                return Ok(());
            }
        }
        let location = self.diff_location(slice);
        let id = slice.id();
        if id.is_none() && slice.has("id") {
            return Err(null_result("String.contains(java.lang.CharSequence)", "ElementDefinition.getId()"));
        }
        if let Some(profile) = id.as_deref().and_then(|id| self.extension_profile_of(id)) {
            // Its profile defines what it can contain.
            if let Some(found) = self.engine().fetch_stated(&profile)? {
                let id_text = "SNAPSHOT_EXTENSION_SLICE_NOT_IN_EXTENSION";
                let text = msg!(id_text, id, found.sd.versioned_url());
                self.note(Severity::Error, &location, text, false);
            }
            return Ok(());
        }
        let text = match id.as_deref().and_then(|id| self.slice_on_slicer(id)) {
            Some(on_slicer) => msg!("SNAPSHOT_EXTENSION_SLICE_ON_SLICER", id, on_slicer),
            None => {
                let id = id.unwrap_or_else(|| format!("{}:{name}", slice.path()));
                msg!("SNAPSHOT_EXTENSION_SLICE_UNIDENTIFIED", id)
            }
        };
        self.note(Severity::Error, &location, text, false);
        Ok(())
    }

    fn diff_by_id(&self, id: &str) -> Option<El> {
        let elements = self.scope.differential.borrow();
        elements.iter().find(|e| e.id().as_deref() == Some(id)).cloned()
    }

    /// The profile of the extension that a nested extension is in.
    fn extension_profile_of(&self, id: &str) -> Option<tree::Primitive> {
        let parent = self.diff_by_id(id.rsplit_once('.')?.0)?;
        let types = parent.types();
        let profiled = types.iter().find(|t| working(t) == "Extension" && has_profile(t))?;
        first_profile(profiled)
    }

    /// The same slice defined on a slicer that this one is in a slice of.
    fn slice_on_slicer(&self, id: &str) -> Option<String> {
        let parts: Vec<&str> = crate::budget::collect(id.split('.'));
        (0..parts.len() - 1).rev().filter(|i| parts[*i].contains(':')).find_map(|i| {
            let mut parts = parts.clone();
            parts[i] = parts[i].split(':').next().unwrap_or_default();
            let id = parts.join(".");
            self.diff_by_id(&id).map(|_| id)
        })
    }

    // Slicing by type.

    /// If the differential states type slices without the sliced element, adds that.
    fn add_type_slicer(&self, matches: &mut Vec<El>, types: &[TypeSlice], path: &str) -> El {
        let stated = matches[0].path();
        let parent = stated.rsplit_once('.').map_or("", |(p, _)| p);
        let slicer = Element::new(tree::with(&[
            ("path", tree::string(&format!("{parent}.{}", tail(path)))),
            ("slicing", make_slicing("type", "$this", "closed")),
        ]));
        let release = crate::version::maj_min(&self.engine().context().version).unwrap_or_default();
        let r4_plus = !["1.0", "1.4", "3.0"].contains(&release.as_str());
        if !r4_plus || !self.engine().options.new_slicing {
            // Before R4, mentioning some types excluded the others.
            let types = types.iter();
            slicer.set_types(types.map(|t| t.type_name.as_deref().map_or_else(tree::object, type_node)).collect());
        }
        let at = self.diff_index(&matches[0]);
        self.scope.differential.borrow_mut().insert(at, slicer.clone());
        matches.insert(0, slicer.clone());
        slicer
    }

    fn check_type_slicing(&self, slicer: &El, path: &str) -> Result<()> {
        let node = slicer.node();
        let Some(slicing) = node.get("slicing") else { return Ok(()) };
        let fail = |what: &str| {
            let id = format!("Error_at_path__in__Type_slicing_with_slicing{what}");
            Err(msg!(&id, path, self.job.derived.shown_url()))
        };
        if slicing.get("ordered").and_then(Node::as_bool) == Some(true) {
            return fail("ordered__true");
        }
        match slicing.list("discriminator") {
            // Some that are all empty are none.
            all if all.iter().all(tree::is_empty) => Ok(()),
            [d] if d.str_at("type") != Some("type") => fail("discriminatortype__type"),
            [d] if d.str_at("path") != Some("$this") => fail("discriminatorpath__this"),
            [_] => Ok(()),
            _ => fail("discriminatorcount__1"),
        }
    }

    /// Type slices are named for the element and the type.
    fn check_type_slice_names(&self, types: &[TypeSlice], path: &str, fix: bool) -> Result<()> {
        let context = self.scope.source_path.as_deref().filter(|p| !p.is_empty()).unwrap_or(path);
        for slice in types {
            let Some(type_name) = &slice.type_name else { continue };
            let name = format!("{}{}", tail(path).replace("[x]", ""), capitalize(type_name));
            match slice.el.slice_name() {
                Some(own) if own != name && !fix => {
                    let id = "Error_at_path__Slice_name_must_be__but_is_";
                    return Err(msg!(id, context, name, own));
                }
                Some(own) if own == name => {}
                None if slice.el.has_slice_name() => return Err(no_slice_name("equals(Object)")),
                _ => slice.el.set_text("sliceName", &name),
            }
            let mut own = slice.el.types();
            // One of which nothing is said does not count, and stays.
            if own.iter().all(tree::is_empty) {
                own.push(type_node(type_name));
                slice.el.set_types(own);
                continue;
            }
            let id = match own.as_slice() {
                [only] if code(only).is_empty() => {
                    return Err(null_result("String.equals(Object)", "ElementDefinition$TypeRefComponent.getCode()"));
                }
                [only] if code(only) == type_name => continue,
                [_] => "Error_at_path__Slice_for_type__has_wrong_type_",
                _ => "Error_at_path__Slice_for_type__has_more_than_one_type_",
            };
            return Err(msg!(id, context, name, type_summary(&own)));
        }
        Ok(())
    }

    fn check_only_mandatory(&self, matches: &[El], i: usize) -> Result<()> {
        if matches.len() == i + 1 {
            return Ok(());
        }
        let id = "Invalid_slicing__there_is_more_than_one_type_slice_at__but_one_of_them__has_min__1_so_the_other_slices_cannot_exist";
        Err(msg!(id, matches[i].path(), matches[i].slice_name()))
    }

    /// The type a slice is for, from what it states or from its name.
    fn slice_type(&self, slice: &El) -> Result<Option<String>> {
        let types = slice.types();
        let path = slice.path();
        let name = slice.slice_name();
        match (types.as_slice(), &name) {
            // An empty code is one, too, and no type has it.
            ([only], _) => Ok(only.str_at("code").map(str::to_string)),
            ([], Some(name)) => {
                let stem = tail(&path).replace("[x]", "");
                let (from, end) = (stem.encode_utf16().count(), name.encode_utf16().count());
                if from > end {
                    return Err(format!("begin {from}, end {end}, length {end}"));
                }
                let suffix = name.get(stem.len()..).unwrap_or_default();
                let lower = uncapitalize(suffix);
                if self.engine().is_data_type(suffix)? {
                    return Ok(Some(suffix.to_string()));
                }
                if self.engine().is_primitive(&lower)? {
                    return Ok(Some(lower));
                }
                let id = "Unexpected_condition_in_differential_typeslicetypelistsize__10_and_implicit_slice_name_does_not_contain_a_valid_type__at_";
                Err(msg!(id, suffix, &path, name))
            }
            ([], None) if slice.has_slice_name() => Err(no_slice_name("substring(int)")),
            _ => {
                let id = "Unexpected_condition_in_differential_typeslicetypelistsize__1_at_";
                Err(msg!(id, &path, name))
            }
        }
    }

    fn remove_from_diff(&self, el: &El) {
        self.scope.differential.borrow_mut().retain(|e| !Rc::ptr_eq(e, el));
    }

    fn newly_sliced_by_type(
        &self,
        cursor: &mut Cursor,
        path: &str,
        mut matches: Vec<El>,
        types: Vec<TypeSlice>,
    ) -> Result<()> {
        let current = cursor.base[cursor.base_at].clone();
        let base_end = end_of(&cursor.base, cursor.base_at)?;
        let shorthand = types.first().is_some_and(|t| t.type_name.is_some());
        let added = match shorthand {
            true => Some(self.add_type_slicer(&mut matches, &types, path)),
            false => {
                let stated = matches[0].path();
                let (wanted, own) = (tail(path), tail(&stated));
                if wanted != own {
                    let corrected = stated.replace(own, wanted);
                    return Err(msg!("ED_PATH_WRONG_TYPE_MATCH", corrected, &stated));
                }
                None
            }
        };
        self.check_type_slicing(&matches[0], path)?;
        self.check_type_slice_names(&types, path, self.engine().options.fix_slice_names)?;

        let mut diff_at = self.diff_index(&matches[0]);
        let mut diff_end = self.end_of_diff(diff_at);
        let slicing = Slicing::done(None, None, 0);
        let slicer = self.run_slice(cursor, &matches[0], base_end, diff_at, diff_end, slicing, None)?;
        let Some(slicer) = slicer else {
            return Err(msg!("Did_not_find_type_root_", matches[0].path()));
        };
        tree::set(&mut slicer.edit(), "slicing", make_slicing("type", "$this", "closed"));
        let for_slices = slicer.duplicate();
        if slicer.types().len() > 1 {
            for_slices.set_min(0);
        }
        let mut fixed: Option<String> = None;
        for i in 1..matches.len() {
            if matches[i].min() > 0 {
                self.check_only_mandatory(&matches, i)?;
                slicer.set_min(1);
                fixed = self.slice_type(&matches[i])?;
            }
            diff_at = self.diff_index(&matches[i]);
            diff_end = self.end_of_diff(diff_at);
            let slicing = Slicing::done(Some(slicer.clone()), None, matches.len() - 1);
            self.run_slice(cursor, &matches[i], base_end, diff_at, diff_end, slicing, Some(&for_slices))?;
        }
        let mut next = diff_end + 1;
        if let Some(added) = added {
            self.remove_from_diff(&added);
            next -= 1;
        }
        if let Some(fixed) = &fixed {
            keep_only_type(&slicer, fixed)?;
        }
        if slicer.max().as_deref() != Some("0") {
            let covered: Vec<String> = types
                .iter()
                .filter_map(|t| {
                    let single = || match t.el.types().as_slice() {
                        [only] if t.el.has_slice_name() => Some(code(only).to_string()),
                        _ => None,
                    };
                    t.type_name.clone().or_else(single)
                })
                .collect();
            let is_covered = |t: &Node| covered.iter().any(|c| c == code(t));
            let own = slicer.types();
            if own.iter().any(|t| !is_covered(t)) {
                if path.contains("xtension.value") && shorthand {
                    slicer.set_types(own.into_iter().filter(is_covered).collect());
                } else {
                    let missing = own.iter().filter(|t| !is_covered(t)).cloned().collect();
                    self.add_implied_slices(&slicer, &current, path, missing)?;
                }
            }
        }
        cursor.base_at = base_end + 1;
        cursor.diff_at = next;
        Ok(())
    }

    /// Processes the base element at the cursor again for one slice.
    #[allow(clippy::too_many_arguments)]
    fn run_slice(
        &self,
        cursor: &Cursor,
        stated: &El,
        base_end: usize,
        diff_at: usize,
        diff_end: usize,
        slicing: Slicing,
        slicer: Option<&El>,
    ) -> Result<Option<El>> {
        let mut inner = cursor.at(cursor.base_at, diff_at);
        self.with(|s| {
            s.base_limit = base_end;
            s.diff_limit = diff_end as isize;
            s.profile_name += &path_tail(stated);
            s.slicing = slicing;
        })
        .run(&mut inner, slicer)
    }

    /// Slicing by type is closed, so types without a slice get one that adds nothing.
    fn add_implied_slices(
        &self,
        slicer: &El,
        base: &Arc<ElementDefinition>,
        path: &str,
        missing: Vec<Node>,
    ) -> Result<()> {
        for t in missing {
            let slice = Element::from_definition(base);
            let engine = self.engine();
            engine.update_urls(&slice, self.job.url, self.scope.web_url.as_deref(), true)?;
            update_base(&slice, &base.source)?;
            let name = format!("{}{}", tail(path).replace("[x]", ""), capitalize(code(&t)));
            slice.set_text("path", &slicer.path());
            slice.remove("slicing");
            slice.set_text("sliceName", &name);
            if let Some(id) = slicer.written_id() {
                slice.set_text("id", &format!("{id}:{name}"));
            }
            slice.set_min(0);
            slice.set_types(vec![t]);
            engine.remove_inapplicable(&slice, true)?;
            let mark = tree::make_extension(IMPLIED_TYPE_SLICE, ("valueBoolean", tree::boolean(true)));
            tree::add_extension(&mut slice.edit(), mark);
            self.add(&slice);
        }
        Ok(())
    }

    // The base is sliced already.

    fn sliced(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        matches: Vec<El>,
    ) -> Result<()> {
        if matches.is_empty() {
            return self.sliced_unmentioned(cursor, current, path);
        }
        match self.type_slices(&matches, path)? {
            Some(types) => self.resliced_by_type(cursor, path, matches, types),
            None => self.resliced(cursor, current, path, matches),
        }
    }

    fn sliced_unmentioned(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
    ) -> Result<()> {
        // JAVA-BUG(child-of-an-inherited-slice): right would be to take the slices that the ids of the differential
        // name.
        if !self.walks_into(&current.path, cursor.diff_at, true) {
            // Copy the element with all its slices and their content.
            while let Some(base) = cursor.base.get(cursor.base_at) {
                if !base.path.starts_with(&current.path) {
                    break;
                }
                let outcome = self.copy(base)?;
                let result_base = cursor.known_base()?;
                if !outcome.path().starts_with(result_base) {
                    let id = "Adding_wrong_path_in_profile___vs_";
                    return Err(msg!(id, &self.scope.profile_name, outcome.path(), result_base));
                }
                // JAVA-BUG(obligation-lost-on-a-slice): right would be `add_obligations` here too.
                mark_extensions(&outcome, false, &self.scope.source_sd.versioned_url());
                self.add(&outcome);
                cursor.base_at += 1;
            }
            return Ok(());
        }
        let outcome = self.copy(current)?;
        update_base(&outcome, &current.source)?;
        self.check_result_base(cursor, &outcome)?;
        self.add(&outcome);
        if has_children(&cursor.base, cursor.base_at)? {
            let mut inner = cursor.at(cursor.base_at + 1, cursor.diff_at);
            self.with(|s| s.slicing = Slicing::default()).run(&mut inner, None)?;
            cursor.base_at = self.after_children(cursor, current)? + 1;
            return Ok(());
        }
        let found = self.type_for_element(cursor.diff_at, &[], &outcome)?;
        cursor.context = found.sd.url.clone();
        let start = cursor.diff_at;
        let from = start + usize::from(self.diff_path(start) == path);
        cursor.diff_at = self.skip_diff_inside(from, path);
        if cursor.diff_at > start {
            let mut inner = self.cursor_in_type(cursor, &found, start);
            let target = outcome.path();
            self.with(|s| {
                s.base_limit = found.sd.elements_or_none().len().saturating_sub(1);
                s.diff_limit = cursor.diff_at as isize - 1;
                s.source_path = Some(path.to_string());
                s.target_path = Some(target);
                s.slicing = Slicing::default();
            })
            .run(&mut inner, None)?;
        }
        cursor.base_at += 1;
        Ok(())
    }

    /// Java's `indexOfFirstNonChild`, which goes one element further than its name says.
    fn after_children(&self, cursor: &Cursor, current: &ElementDefinition) -> Result<usize> {
        let limit = self.scope.base_limit;
        if cursor.base_at + 1 == limit {
            return Ok(limit + 1);
        }
        for i in cursor.base_at + 1..limit.min(cursor.base.len()) {
            if !cursor.base[i].has_path() {
                return Err(no_path("startsWith(String)"));
            }
            if !is_child(&cursor.base[i].path, &current.path) {
                return Ok(i + 1);
            }
        }
        Ok(limit + 1)
    }

    fn resliced(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        matches: Vec<El>,
    ) -> Result<()> {
        let engine = self.engine();
        let source_url = self.scope.source_sd.versioned_url();
        let first = &matches[0];
        let slicing = current.slicing.as_ref().expect("the caller checked");
        let closed = slicing.rules == Some(SlicingRules::Closed);
        if first.has_slicing() {
            self.check_compatible_slicing(cursor, current, first)?;
        }
        let mut outcome = self.copy(current)?;
        update_base(&outcome, &current.source)?;
        let mut next = 0;
        if first.has_slicing() || !first.has_slice_name() {
            update_slicing(&outcome, &first.node());
            let mut merges = Merges::new();
            self.merge_type_profile(&outcome, first, &current.source, "", &mut merges)?;
            let (name, at) = (&self.scope.profile_name, self.diff_location(first));
            let source = &self.scope.source_sd;
            engine.update_from_definition(self.job, &outcome, first, name, source, &at, false)?;
            mark_type_profiles(&outcome, &current.source, &merges);
        } else {
            outcome.auto_added_slicing.set(true);
        }
        mark_extensions(&outcome, false, &cursor.sd.versioned_url());
        self.add(&outcome);
        if !first.has_slice_name() {
            next += 1;
        }
        if self.walks_into(path, cursor.diff_at, false) {
            self.walk_into_slicer(cursor, path, first, &outcome)?;
        } else if first_code(current)? == Some("BackboneElement") {
            for base in &cursor.base[cursor.base_at + 1..=end_of(&cursor.base, cursor.base_at)?] {
                outcome = self.copy(base)?;
                mark_extensions(&outcome, false, &source_url);
                self.add(&outcome);
            }
        }

        // Inherited slices, in their order.
        let slices = siblings(&cursor.base, cursor.base_at);
        for (n, at) in slices.iter().enumerate() {
            let inherited = cursor.base[*at].clone();
            cursor.base_at = *at;
            outcome = self.copy(&inherited)?;
            update_base(&outcome, &current.source)?;
            outcome.remove("slicing");
            mark_extensions(&outcome, false, &source_url);
            if !outcome.path().starts_with(cursor.known_base()?) {
                return Err(msg!("Adding_wrong_path"));
            }
            let candidate = matches.get(next).filter(|m| m.has_slice_name());
            if candidate.is_some_and(|m| m.slice_name().is_none()) {
                return Err(no_slice_name("equals(Object)"));
            }
            let stated = candidate.filter(|m| m.slice_name() == inherited.slice_name);
            if let Some(stated) = stated {
                let base_end = end_of(&cursor.base, *at)?;
                let diff_at = self.diff_index(stated);
                let diff_end = self.end_of_diff(diff_at);
                let slicing = Slicing::done(None, None, 0);
                self.run_slice(cursor, stated, base_end, diff_at, diff_end, slicing, None)?;
                cursor.base_at = base_end;
                cursor.diff_at = diff_end + 1;
                next += 1;
            } else {
                self.add(&outcome);
                cursor.base_at += 1;
                while let Some(base) = cursor.base.get(cursor.base_at) {
                    if !base.path.starts_with(&current.path) || base.path == current.path {
                        break;
                    }
                    outcome = self.copy(base)?;
                    if !outcome.path().starts_with(cursor.known_base()?) {
                        return Err(msg!("Adding_wrong_path"));
                    }
                    mark_extensions(&outcome, false, &source_url);
                    self.add(&outcome);
                    cursor.base_at += 1;
                }
                cursor.base_at -= 1;
            }
            // New reslices come right after the slice they are of and its inherited reslices.
            let group = inherited.slice_name.as_deref().map(slice_group);
            let next_group = slices.get(n + 1).map(|i| cursor.base[*i].slice_name.as_deref().map(slice_group));
            let is_last = group.is_none() || next_group != Some(group);
            if closed || !is_last {
                continue;
            }
            while let Some(stated) = matches.get(next) {
                let name = stated.slice_name();
                if group.is_some() && name.is_none() && stated.has_slice_name() {
                    return Err(no_slice_name("startsWith(String)"));
                }
                let is_reslice = matches!((&name, group), (Some(n), Some(g))
                    if n.strip_prefix(g).is_some_and(|r| r.starts_with('/')));
                let known = slices.iter().any(|i| cursor.base[*i].slice_name == name);
                if !is_reslice || known {
                    break;
                }
                outcome = self.new_slice(cursor, current, path, stated)?;
                next += 1;
            }
        }
        if closed && next < matches.len() && stem(&current.path).is_none() {
            let id = "The_base_snapshot_marks_a_slicing_as_closed_but_the_differential_tries_to_extend_it_in__at__";
            return Err(msg!(id, &self.scope.profile_name, &current.path, path));
        }
        if next < matches.len() {
            for stated in &matches[next..] {
                let name = stated.slice_name();
                for i in &slices {
                    match &cursor.base[*i].slice_name {
                        None => return Err(no_slice_name("equals(Object)")),
                        inherited if *inherited == name => return Err(msg!("Named_items_are_out_of_order_in_the_slice")),
                        _ => {}
                    }
                }
                outcome = self.new_slice(cursor, current, path, stated)?;
            }
            if outcome.has("contentReference") {
                outcome.set_types(Vec::new());
            }
        }
        cursor.base_at += 1;
        Ok(())
    }

    fn check_compatible_slicing(
        &self,
        cursor: &Cursor,
        current: &ElementDefinition,
        stated: &El,
    ) -> Result<()> {
        let node = stated.node();
        let new = node.get("slicing").expect("the caller checked");
        let old = current.source.get("slicing").expect("the caller checked");
        let fail = |what: &str, at: &str| {
            let id = format!("Slicing_rules_on_differential__do_not_match_those_on_base___{what}___");
            let (new, old) = (summarize_slicing(new)?, summarize_slicing(old)?);
            Err(msg!(&id, new, old, &current.path, at))
        };
        let ordered = |n: &Node| n.get("ordered").and_then(Node::as_bool);
        if tree::has(new, "ordered") && tree::has(old, "ordered") && ordered(new) != ordered(old) {
            return fail("order", &cursor.context);
        }
        let (dn, dold) = (new.list("discriminator"), old.list("discriminator"));
        // Java takes for granted that the new ones have both.
        let part = |n: &Node, name: &str| n.str_at(name).filter(|v| name == "path" || !v.is_empty()).map(str::to_string);
        let same = |a: &Node, b: &Node, name: &str, class: &str, get: &str| match part(a, name) {
            Some(v) => Ok(part(b, name) == Some(v)),
            None => Err(format!(
                "Cannot invoke \"{class}.equals(Object)\" because the return value of \"org.hl7.fhir.model.core.ElementDefinition$ElementDefinitionSlicingDiscriminatorComponent.{get}()\" is null"
            )),
        };
        let mut fits = dn.is_empty() || dn.len() >= dold.len();
        for (a, b) in dn.iter().zip(dold) {
            fits = fits
                && same(a, b, "type", "org.hl7.fhir.model.core.ElementDefinition$DiscriminatorType", "getType")?
                && same(a, b, "path", "String", "getPath")?;
        }
        if !fits {
            return fail("disciminator", self.job.derived.shown_url());
        }
        let compatible = match (new.str_at("rules"), old.str_at("rules")) {
            (None, _) | (_, None | Some("open")) => true,
            // JAVA-BUG(closed-and-open-at-end): right would be the other way round.
            (Some("openAtEnd"), Some("closed")) => true,
            (a, b) => a == b,
        };
        if stem(&current.path).is_none() && !compatible {
            return fail("rule", &cursor.context);
        }
        Ok(())
    }

    fn walk_into_slicer(&self, cursor: &mut Cursor, path: &str, stated: &El, outcome: &El) -> Result<()> {
        let base_end = end_of(&cursor.base, cursor.base_at)?;
        let index = self.diff_index(stated);
        let diff_at = index + usize::from(stated.has_slicing());
        let diff_end = self.end_of_diff(index);
        if base_end > cursor.base_at {
            let mut inner = cursor.at(cursor.base_at + 1, diff_at);
            self.with(|s| {
                s.base_limit = base_end;
                s.diff_limit = diff_end as isize;
                s.profile_name += &path_tail(stated);
                s.slicing = Slicing::default();
            })
            .run(&mut inner, None)?;
            return Ok(());
        }
        let current = &cursor.base[cursor.base_at];
        let types = current.source.list("type");
        let [only] = types else {
            let id = "Differential_walks_into____but_the_base_does_not_and_there_is_not_a_single_fixed_type_The_type_is__This_is_not_handled_yet";
            return Err(self.engine().session.fatal(msg!(id, path, stated.describe(), current.type_summary())));
        };
        let Some(found) = self.engine().profile_for_type(only, self.job.derived)? else {
            return Err(msg!("Unknown_type__at_", type_text(only), stated.path()));
        };
        cursor.context = found.sd.url.clone();
        cursor.diff_at = self.skip_diff_inside(cursor.diff_at, path);
        let mut inner = self.cursor_in_type(cursor, &found, diff_at);
        let target = outcome.path();
        self.with(|s| {
            s.base_limit = found.sd.elements_or_none().len().saturating_sub(1);
            s.diff_limit = diff_end as isize;
            s.source_path = Some(path.to_string());
            s.target_path = Some(target);
            // Content references that led here do not apply inside another type.
            s.redirects.clear();
            s.slicing = Slicing::default();
        })
        .run(&mut inner, None)?;
        Ok(())
    }

    /// Adds a slice that the base does not have, with its content.
    fn new_slice(
        &self,
        cursor: &mut Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        stated: &El,
    ) -> Result<El> {
        let engine = self.engine();
        let id = stated.id().unwrap_or_default();
        let last = tail(&id);
        let mut slice_template = None;
        let template = if last.contains('/') {
            let resliced = self.resliced_element(&id, last)?;
            // The slice that is sliced again is not there.
            let resliced = resliced.ok_or("Cannot invoke \"org.hl7.fhir.model.core.ElementDefinition.copy(java.util.EnumSet)\" because \"template\" is null")?;
            let node = resliced.node();
            node.clone()
        } else {
            // Not from the slicer: its rules apply to all slices anyway.
            slice_template = self.find_template(&cursor.sd, current)?;
            let from = slice_template.as_ref().map_or(current, |t| &t.element);
            from.source.clone()
        };
        let outcome = Element::new(template.clone());
        engine.update_urls(&outcome, self.job.url, self.scope.web_url.as_deref(), true)?;
        if slice_template.is_some() {
            outcome.set_text("path", &current.path);
            outcome.set_text("id", &current.id);
            outcome.remove("sliceName");
        }
        let target = self.target_path(&outcome.path());
        outcome.set_text("path", &target);
        update_base(&outcome, &current.source)?;
        outcome.remove("slicing");
        outcome.set_min(0);
        if !outcome.path().starts_with(cursor.known_base()?) {
            return Err(msg!("Adding_wrong_path"));
        }
        mark_extensions(&outcome, false, &self.scope.source_sd.versioned_url());
        self.add(&outcome);
        let mut merges = Merges::new();
        let suffix = format!(":{}", stated.slice_name().unwrap_or_else(|| "null".into()));
        self.merge_type_profile(&outcome, stated, &template, &suffix, &mut merges)?;
        let (name, at) = (&self.scope.profile_name, self.diff_location(stated));
        let source = &self.scope.source_sd;
        engine.update_from_definition(self.job, &outcome, stated, name, source, &at, false)?;
        if is_extension_path(&current.path) {
            self.check_new_extension(stated, &outcome.types())?;
        }
        self.apply_profile_cardinality(&outcome, &mut merges)?;
        mark_type_profiles(&outcome, &template, &merges);

        cursor.diff_at = self.diff_index(stated) + 1;
        let types = outcome.types();
        let stated_path = stated.path();
        if types.is_empty() || cursor.diff_at >= self.diff_len() || !outcome.path().contains('.') || base_walks_in(cursor)? {
            return Ok(outcome);
        }
        if !starts_within(&self.diff_path(cursor.diff_at), &stated_path) {
            return Ok(outcome);
        }
        if types.len() > 1 && types.iter().any(|t| code(t) != "Reference") {
            let id = "_has_children__and_multiple_types__in_profile_";
            let at = self.diff_path(cursor.diff_at);
            return Err(msg!(id, stated_path, at, type_code(&types), &self.scope.profile_name));
        }
        let start = cursor.diff_at;
        let end = self.skip_diff_inside(start, &stated_path);
        if matches!(code(&types[0]), "Base" | "Element" | "BackboneElement") {
            cursor.diff_at = end;
            self.walk_into_new_slice(cursor, current, path, stated, slice_template, start)?;
            return Ok(outcome);
        }
        let Some(found) = engine.profile_for_type(&types[0], self.job.derived)? else {
            return Err(self.unknown_type(&stated_path, cursor.diff_at, &types));
        };
        cursor.context = found.sd.url.clone();
        cursor.diff_at = end;
        let mut inner = self.cursor_in_type(cursor, &found, start);
        let target = outcome.path();
        self.with(|s| {
            s.base_limit = found.sd.elements_or_none().len().saturating_sub(1);
            s.diff_limit = end as isize - 1;
            s.profile_name += &path_tail(stated);
            s.source_path = Some(stated_path);
            s.target_path = Some(target);
            // These paths have been through the redirection.
            s.redirects.clear();
            s.slicing = Slicing::default();
        })
        .run(&mut inner, None)?;
        Ok(outcome)
    }

    /// An extension or resource profile limits how often it can be used.
    fn apply_profile_cardinality(&self, outcome: &El, merges: &mut Merges) -> Result<()> {
        let all: Vec<_> = outcome.types().iter().flat_map(profiles).collect();
        let [only] = all.as_slice() else { return Ok(()) };
        let found = self.engine().fetch_stated(only)?.filter(|f| !is_data_type_profile(&f.sd));
        let Some(found) = found else { return Ok(()) };
        if found.sd.kind == SdKind::Resource {
            merges.insert(without_version(only.text().unwrap_or_default()).to_string(), "partial");
        }
        let Some(root) = found.sd.root_or_none() else { return Ok(()) };
        if root.min() > 0 && outcome.min() == 0 {
            outcome.set_min(root.min());
        }
        let repeats = |max: Option<&str>| !matches!(max, Some("0" | "1"));
        if !repeats(root.max.as_deref()) && repeats(outcome.max().as_deref()) {
            tree::copy_element(&root.source, &mut outcome.edit(), "max");
        }
        Ok(())
    }

    /// The content of a new slice comes from where the slice itself came from.
    #[allow(clippy::too_many_arguments)]
    fn walk_into_new_slice(
        &self,
        cursor: &Cursor,
        current: &Arc<ElementDefinition>,
        path: &str,
        stated: &El,
        template: Option<Template>,
        start: usize,
    ) -> Result<()> {
        let mut sd = cursor.sd.clone();
        let mut base = cursor.base.clone();
        let mut parent = current.clone();
        let root = cursor.base[0].path.clone();
        let (mut source_path, mut target_path) = (root.clone(), root);
        let mut via_reference = false;
        if let Some(t) = template.filter(|t| t.element.path == current.path) {
            let elements = t.sd.elements_or_none();
            let at = elements.iter().position(|e| Arc::ptr_eq(e, &t.element));
            let at = at.expect("templates come from the snapshot");
            let next = elements.get(at + 1);
            let has_content = next.is_some_and(|n| is_child(&n.path, &t.element.path));
            match stated_reference(&t.element.source).filter(|_| !has_content) {
                Some(reference) => {
                    let reference = &reference?;
                    let scoped = self.with(|s| s.source_sd = t.sd.clone());
                    if let Some(target) = scoped.resolve_reference(elements, reference)? {
                        source_path = target.element.path.clone();
                        target_path = current.path.clone();
                        via_reference = true;
                        base = target.sd.elements_or_none().clone();
                        sd = target.sd;
                        parent = target.element;
                    }
                }
                None => {
                    base = elements.clone();
                    sd = t.sd.clone();
                    parent = t.element.clone();
                }
            }
        }
        let at = base.iter().position(|e| Arc::ptr_eq(e, &parent));
        let at = at.expect("the parent is in its structure");
        let mut last = at + 1;
        while base.get(last + 1).is_some_and(|e| is_child(&e.path, &parent.path)) {
            last += 1;
        }
        let mut inner = cursor.moved_to(sd.clone(), base, at + 1, start);
        self.with(|s| {
            s.base_limit = last;
            s.diff_limit = cursor.diff_at as isize - 1;
            s.profile_name += &path_tail(stated);
            s.source_path = Some(source_path);
            s.target_path = Some(target_path);
            if via_reference {
                s.redirects.push(path.to_string());
            }
            s.slicing = Slicing::default();
            if !same_sd(&sd, &s.source_sd) {
                s.source_sd = sd;
            }
        })
        .run(&mut inner, None)?;
        Ok(())
    }

    /// The element that inherited slices were made from: the sliced element as it was before it was
    /// sliced, found by going back through the base definitions.
    fn find_template(
        &self,
        sd: &Arc<StructureDefinition>,
        slicer: &Arc<ElementDefinition>,
    ) -> Result<Option<Template>> {
        if slicer.id.is_empty() || !sd.elements_or_none().iter().any(|e| Arc::ptr_eq(e, slicer)) {
            return Ok(None);
        }
        let mut found = Template { sd: sd.clone(), element: slicer.clone() };
        for _ in 0..=51 {
            if found.element.slicing.is_none() || !found.sd.constraint {
                return Ok(Some(found));
            }
            let Some(base) = &found.sd.base else { return Ok(None) };
            Rule::of(&found.sd.source, "baseDefinition")?;
            let Some(parent) = self.engine().fetch(base) else { return Ok(None) };
            let Some(next) = self.find_by_id(&parent.sd, &found.element.id, 0)? else {
                return Ok(None);
            };
            found = next;
        }
        Ok(None)
    }

    /// Finds an element by id in a structure, or without the slices it is in, or in the types of the
    /// elements above it.
    fn find_by_id(&self, sd: &Arc<StructureDefinition>, id: &str, depth: usize) -> Result<Option<Template>> {
        if sd.lacks_snapshot() || depth > 10 {
            return Ok(None);
        }
        let unsliced = unsliced_id(id);
        for id in [id, &unsliced] {
            if let Some(e) = sd.element_by_id(id) {
                return Ok(Some(Template { sd: sd.clone(), element: e.clone() }));
            }
        }
        let parts: Vec<&str> = crate::budget::collect(unsliced.split('.'));
        for i in (1..parts.len()).rev() {
            let Some(parent) = sd.element_by_id(&parts[..i].join(".")) else { continue };
            let [only] = parent.types.as_slice() else { return Ok(None) };
            if only.profiles.len() > 1 || parent.content_reference.is_some() {
                return Ok(None);
            }
            let found = match only.profiles.first() {
                Some(p) => {
                    Rule::at(&only.source, "profile", 0)?;
                    self.engine().fetch(p)
                }
                None => self.engine().fetch_type(&only.code)?,
            };
            let Some(found) = found else { return Ok(None) };
            let id = format!("{}.{}", found.sd.type_name, parts[i..].join("."));
            return self.find_by_id(&found.sd, &id, depth + 1);
        }
        Ok(None)
    }

    fn resliced_by_type(
        &self,
        cursor: &mut Cursor,
        path: &str,
        mut matches: Vec<El>,
        types: Vec<TypeSlice>,
    ) -> Result<()> {
        let current = cursor.base[cursor.base_at].clone();
        let template = self.find_template(&cursor.sd, &current)?;
        let base_end = end_of(&cursor.base, cursor.base_at)?;
        let shorthand = types.first().is_some_and(|t| t.type_name.is_some())
            || (matches[0].has_slice_name() && !matches[0].has_slicing());
        let added = shorthand.then(|| self.add_type_slicer(&mut matches, &types, path));
        self.check_type_slicing(&matches[0], path)?;
        self.check_type_slice_names(&types, path, false)?;

        let mut diff_at = self.diff_index(&matches[0]);
        let mut diff_end = self.end_of_diff(diff_at);
        let slicing = Slicing::done(None, Some(path), 0);
        let slicer = self.run_slice(cursor, &matches[0], base_end, diff_at, diff_end, slicing, None)?;
        let Some(slicer) = slicer else {
            return Err(msg!("Did_not_find_type_root_", matches[0].path()));
        };
        tree::set(&mut slicer.edit(), "slicing", make_slicing("type", "$this", "closed"));

        let all = base_type_slices(&cursor.base, cursor.base_at)?;
        let after = all.last().map_or(base_end, |s| s.end) + 1;
        // Slices that only stood for types without one are made again where they are still needed.
        let mut inherited: Vec<BaseTypeSlice> = all
            .into_iter()
            .filter(|s| !tree::has_extension(&s.definition.source, IMPLIED_TYPE_SLICE))
            .collect();
        let mut covered: Vec<String> = inherited.iter().filter_map(|s| s.type_name.clone()).collect();
        let mut fixed: Option<String> = None;
        for i in 1..matches.len() {
            let type_name = self.slice_type(&matches[i])?;
            if matches[i].min() > 0 {
                self.check_only_mandatory(&matches, i)?;
                fixed = type_name.clone();
            }
            diff_at = self.diff_index(&matches[i]);
            diff_end = self.end_of_diff(diff_at);
            covered.extend(type_name.clone());
            let known = inherited.iter_mut().find(|s| type_name.is_some() && s.type_name == type_name);
            let mut source = None;
            let (mut inner, end) = match (known, &template) {
                (Some(slice), _) => {
                    slice.handled = true;
                    (cursor.at(slice.start, diff_at), slice.end)
                }
                (None, Some(t)) if t.element.path == current.path => {
                    let elements = t.sd.elements_or_none().clone();
                    let at = elements.iter().position(|e| Arc::ptr_eq(e, &t.element));
                    let at = at.expect("templates come from the snapshot");
                    let end = end_of(&elements, at)?;
                    source = Some(t.sd.clone());
                    (cursor.moved_to(t.sd.clone(), elements, at, diff_at), end)
                }
                (None, _) => (cursor.at(cursor.base_at, diff_at), base_end),
            };
            self.with(|s| {
                s.base_limit = end;
                s.diff_limit = diff_end as isize;
                s.profile_name += &path_tail(&matches[i]);
                s.slicing = Slicing::done(Some(slicer.clone()), Some(path), 0);
                if let Some(sd) = source.filter(|sd| !same_sd(sd, &s.source_sd)) {
                    s.source_sd = sd;
                }
            })
            .run(&mut inner, None)?;
        }
        let mut next = diff_end + 1;
        if let Some(added) = added {
            self.remove_from_diff(&added);
            next -= 1;
        }
        if let Some(fixed) = &fixed {
            keep_only_type(&slicer, fixed)?;
        }
        for slice in inherited.iter().filter(|s| !s.handled) {
            // Processed with a differential that says nothing.
            let nothing = tree::with(&[("path", tree::string(&slice.definition.path))]);
            let differential = Rc::new(RefCell::new(vec![Element::new(nothing)]));
            let mut inner = cursor.at(slice.start, 0);
            self.with(|s| {
                s.differential = differential;
                s.base_limit = slice.end;
                s.diff_limit = 0;
                s.profile_name += tail(&slice.definition.path);
                s.slicing = Slicing::done(Some(slicer.clone()), Some(path), 0);
            })
            .run(&mut inner, None)?;
        }
        if slicer.max().as_deref() != Some("0") {
            let missing = slicer.types().into_iter();
            let missing = missing.filter(|t| !covered.iter().any(|c| c == code(t))).collect();
            let base = template.map_or(current, |t| t.element);
            self.add_implied_slices(&slicer, &base, path, missing)?;
        }
        cursor.base_at = after;
        cursor.diff_at = next;
        Ok(())
    }
}

/// Later elements at the level of the one at `at` with its path: its slices.
fn siblings(base: &[Arc<ElementDefinition>], at: usize) -> Vec<usize> {
    let path = &base[at].path;
    let same = |p: &str| {
        p == path || stem(path).is_some_and(|s| p.strip_prefix(s).is_some_and(|r| !r.contains('.')))
    };
    let in_reach = base.iter().enumerate().skip(at + 1).take_while(|(_, e)| e.path.len() >= path.len());
    in_reach.filter(|(_, e)| same(&e.path)).map(|(i, _)| i).collect()
}

fn base_type_slices(base: &[Arc<ElementDefinition>], at: usize) -> Result<Vec<BaseTypeSlice>> {
    let path = &base[at].path;
    let mut slices = Vec::new();
    let mut start = end_of(base, at)? + 1;
    while let Some(slice) = base.get(start).filter(|e| e.path == *path && e.has_slice_name()) {
        let end = end_of(base, start)?;
        slices.push(BaseTypeSlice {
            definition: slice.clone(),
            type_name: slice.types.first().map(|t| t.raw_code.clone()),
            start,
            end,
            handled: false,
        });
        start = end + 1;
    }
    Ok(slices)
}

/// `.name[profiles]`, to show in messages where processing was.
fn path_tail(el: &El) -> String {
    let types = el.types();
    let profiles = types.first().map(profiles).filter(|p| !p.is_empty());
    let profiles = profiles.map(|p| format!("[{}]", print_list(&p))).unwrap_or_default();
    format!(".{}{profiles}", tail(&el.path()))
}

/// Where an element has its content from, and Java's fault if only an id or extensions stand there.
fn stated_reference(node: &Node) -> Option<Result<String>> {
    // JAVA-BUG(property-without-a-value): such a reference is followed. Right would be to take it for none.
    let absent = || "Cannot invoke \"String.startsWith(String)\" because \"contentReference\" is null".to_string();
    tree::has(node, "contentReference").then(|| text(node, "contentReference").ok_or_else(absent))
}

/// An element with a content reference takes the types and constraints of what it refers to.
fn replace_reference(outcome: &El, target: &ElementDefinition) -> Result<()> {
    outcome.remove("contentReference");
    outcome.set_types(target.source.list("type").to_vec());
    let mut node = outcome.edit();
    let mut keys = Keys::of(&node);
    for c in target.source.list("constraint") {
        if !keys.has(c.str_at("key"))? {
            keys.add(c);
            tree::list_mut(&mut node, "constraint").push(c.clone());
        }
    }
    Ok(())
}

fn inherited_profile(base: &Node, url: &str) -> Option<tree::Primitive> {
    let url = without_version(url);
    let same = |p: &tree::Primitive| p.text().is_some_and(|p| without_version(p) == url);
    base.list("type").iter().flat_map(profiles).find(same)
}

/// Records on each type profile how much of its root applies to the element already, so that the
/// validator knows what is left to check.
fn mark_type_profiles(outcome: &El, base: &Node, merges: &Merges) {
    let mut node = outcome.edit();
    // Also a profile without a value gets the mark, and counts as one from then on.
    if node.list("type").iter().all(|t| profiles(t).is_empty()) {
        return;
    }
    for t in tree::list_mut(&mut node, "type") {
        if working(t) == "Extension" {
            continue;
        }
        let mut items = profiles(t);
        for item in &mut items {
            if item.extension(TYPE_PROFILE_CONSTRAINTS).is_some() {
                continue;
            }
            let url = without_version(item.text().unwrap_or_default()).to_string();
            let status = match (merges.get(url.as_str()), inherited_profile(base, &url)) {
                (Some(status), _) => Some(status.to_string()),
                (None, None) => Some("none".to_string()),
                (None, Some(inherited)) => {
                    let extra = inherited.extra.as_ref();
                    extra.and_then(|e| tree::extension_text(e, TYPE_PROFILE_CONSTRAINTS)).map(str::to_string)
                }
            };
            if let Some(status) = status {
                let value = ("valueCode", tree::string(&status));
                let mark = tree::make_extension(TYPE_PROFILE_CONSTRAINTS, value);
                tree::add_extension(item.extra_mut(), mark);
            }
        }
        tree::set_primitives(t, "profile", items);
    }
}

/// What Java says where it uses the name of a slice that is there without a value.
fn no_slice_name(called: &str) -> String {
    let name = "org.hl7.fhir.model.core.ElementDefinition.getSliceName()";
    format!("Cannot invoke \"String.{called}\" because the return value of \"{name}\" is null")
}
