//! The route from the root to the element being validated, as in Java's `NodeStack`.
//!
//! Some parts change after others have been derived from them, so they are cells.

use super::node::El;
use crate::context::Context;
use crate::definitions::ElementDefinition;
use crate::element::{type_tail, Special};
use crate::fhirpath::text::uncapitalize;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

type Ids = Rc<RefCell<HashMap<String, El>>>;

pub struct Path {
    pub el: El,
    pub parent: Option<Rc<Path>>,
    pub definition: Option<Arc<ElementDefinition>>,
    literal: RefCell<Rc<str>>,
    /// Definition paths that describe this element without what is around it, such as its type.
    types: Vec<String>,
    /// How to get others from those of the parent: the name that has to be real there, and what follows.
    /// Whole paths would take memory by the cube of the depth.
    steps: Vec<(String, String)>,
    ids: RefCell<Ids>,
    language: RefCell<Option<String>>,
    contained: Cell<bool>,
    reset_point: Cell<bool>,
}

/// Path of an element from the root of its tree.
fn tree_path(context: &Context, el: &El, first: bool) -> String {
    let Some(parent) = el.parent() else { return el.path.clone() };
    let mut node = el.name.rsplit('/').next().unwrap_or(&el.name).to_string();
    if let (Some(index), None) = (el.index, el.special) {
        node += &format!("[{index}]");
    }
    if !first && el.is_resource(context) {
        let id = el.id_text().unwrap_or_else(|| "null".into());
        node += &format!("/*{}/{id}*/", el.fhir_type(context));
    }
    format!("{}.{node}", tree_path(context, &parent, false))
}

impl Path {
    pub fn new(context: &Context, el: El, language: Option<String>) -> Rc<Path> {
        let literal = tree_path(context, &el, true);
        let types = vec![type_tail(&el.fhir_type(context)).to_string()];
        Rc::new(Path { literal: RefCell::new(literal.into()), types, ..Path::bare(el, language) })
    }

    /// Path of a resource reached by following a reference from `reference_path`.
    pub fn resolved(el: El, reference_path: &str, language: Option<String>) -> Rc<Path> {
        let (head, rest) = el.name.split_at(el.name.find('.').unwrap_or(el.name.len()));
        let literal = format!("{reference_path}.resolve().ofType({head}){rest}");
        Rc::new(Path { literal: RefCell::new(literal.into()), ..Path::bare(el, language) })
    }

    fn bare(el: El, language: Option<String>) -> Path {
        Path {
            el,
            parent: None,
            definition: None,
            literal: RefCell::new("".into()),
            types: Vec::new(),
            steps: Vec::new(),
            ids: RefCell::default(),
            language: RefCell::new(language),
            contained: Cell::new(false),
            reset_point: Cell::new(false),
        }
    }

    /// FHIRPath of the element, used as the location of messages.
    pub fn literal(&self) -> Rc<str> {
        self.literal.borrow().clone()
    }

    /// Appends steps to the literal path. A step written `:n` is an index.
    pub fn literal_with(&self, steps: &[&str]) -> String {
        steps.iter().fold(self.literal().to_string(), |path, step| match step.strip_prefix(':') {
            Some(index) => format!("{path}[{index}]"),
            None => format!("{path}.{step}"),
        })
    }

    /// Notes which resource is at this place.
    pub fn comment(&self, resource_type: &str, id: Option<&str>) {
        let text = format!("{}/*{resource_type}/{}*/", self.literal(), id.unwrap_or("null"));
        *self.literal.borrow_mut() = text.into();
    }

    /// Moves to a child. `count` is its index if it repeats; `type_root` is the first element of
    /// its type's definition, if that is known.
    pub fn push(
        self: &Rc<Path>,
        context: &Context,
        el: El,
        count: Option<usize>,
        definition: Option<Arc<ElementDefinition>>,
        type_root: Option<&ElementDefinition>,
    ) -> Rc<Path> {
        let definition = definition.unwrap_or_else(|| el.property.definition.clone());
        let literal = format!("{}.{}", self.literal(), child_step(context, &el, count));
        crate::budget::look_for(literal.len());

        let (mut types, mut steps) = (Vec::new(), Vec::new());
        if let Some(root) = type_root {
            let tail = definition.tail();
            steps.push((tail.to_string(), tail.to_string()));
            if let Some(base) = tail.strip_suffix("[x]") {
                steps.push((tail.to_string(), format!("{base}.ofType({})", root.path)));
                steps.push((tail.to_string(), format!("{base}{}", root.path)));
            }
            types.push(match root.path.as_str() {
                "Resource" => el.fhir_type(context),
                name => name.to_string(),
            });
        } else {
            steps.push((el.name.clone(), el.name.clone()));
            match &definition.content_reference {
                Some(r) => types.push(r.split_once('#').map_or(r.as_str(), |(_, id)| id).to_string()),
                None => types.extend(definition.types.iter().map(|t| t.code.clone())),
            }
        }
        Rc::new(Path {
            el,
            parent: Some(self.clone()),
            definition: Some(definition),
            literal: RefCell::new(literal.into()),
            types,
            steps,
            ids: RefCell::new(self.ids.borrow().clone()),
            language: self.language.clone(),
            contained: self.contained.clone(),
            reset_point: Cell::new(false),
        })
    }

    /// Moves to a child that is described by its own property.
    pub fn enter(self: &Rc<Path>, context: &Context, el: El, count: Option<usize>) -> Rc<Path> {
        let definition = el.property.definition.clone();
        self.push(context, el, count, Some(definition.clone()), Some(&definition))
    }

    /// Every definition path that could describe this element, for extension contexts.
    pub fn logical(&self) -> BTreeSet<String> {
        let mut all: BTreeSet<String> = self.types.iter().cloned().collect();
        let around = self.parent.as_ref().filter(|_| !self.steps.is_empty()).map(|p| p.logical()).unwrap_or_default();
        for (name, step) in &self.steps {
            all.extend(around.iter().filter(|p| is_real_step(p, name)).map(|p| format!("{p}.{step}")));
        }
        all
    }

    /// Whether a definition path could describe this element.
    pub fn is_described_by(&self, path: &str) -> bool {
        let follows = |(name, step): &(String, String)| {
            let around = path.strip_suffix(step.as_str()).and_then(|p| p.strip_suffix('.'));
            around.is_some_and(|a| is_real_step(a, name) && self.parent.as_ref().is_some_and(|p| p.is_described_by(a)))
        };
        self.types.iter().any(|t| t == path) || self.steps.iter().any(follows)
    }

    /// Element ids seen since the enclosing resource started.
    pub fn ids(&self) -> Ids {
        self.ids.borrow().clone()
    }

    /// Starts a new scope for element ids, as a resource does.
    pub fn reset_ids(&self) {
        *self.ids.borrow_mut() = Rc::default();
        self.reset_point.set(true);
    }

    pub fn is_reset_point(&self) -> bool {
        self.reset_point.get()
    }

    pub fn language(&self) -> Option<String> {
        self.language.borrow().clone()
    }

    pub fn set_language(&self, language: String) {
        *self.language.borrow_mut() = Some(language);
    }

    pub fn is_contained(&self) -> bool {
        self.contained.get()
    }

    pub fn set_contained(&self) {
        self.contained.set(true);
    }

    pub fn in_bundle(&self) -> bool {
        self.el.property.definition.base_path.as_deref() == Some("Bundle")
            || self.parent.as_ref().is_some_and(|p| p.in_bundle())
    }
}

/// Last step of a child's literal path: `name`, `name[0]` or `name.ofType(Type)`.
pub fn child_step(context: &Context, el: &El, count: Option<usize>) -> String {
    let name = &el.name;
    if let Some(count) = count {
        return format!("{name}[{count}]");
    }
    if el.special.is_none() && el.property.is_list() {
        return format!("{name}[0]");
    }
    choice_step(context, el).unwrap_or_else(|| name.clone())
}

/// `name.ofType(Type)`, for a choice.
fn choice_step(context: &Context, el: &El) -> Option<String> {
    if !el.property.is_choice() {
        return None;
    }
    let Some(base) = el.property.name().strip_suffix("[x]") else {
        return Some(el.property.name().to_string());
    };
    let type_part = el.name.get(base.len()..).unwrap_or_default();
    let primitive = uncapitalize(type_part);
    let type_part = if context.is_primitive(&primitive) { &primitive } else { type_part };
    Some(format!("{base}.ofType({type_part})"))
}

/// A child with its index among siblings of the same name, if it can repeat.
pub struct Step {
    pub el: El,
    pub count: Option<usize>,
    pub path: String,
}

/// The children of an element with their paths, as Java's `ChildIterator` gives them.
pub fn steps(context: &Context, base: &str, parent: &El) -> Vec<Step> {
    let children: Vec<El> = parent.all_children().collect();
    let mut steps = Vec::new();
    let mut last = 0;
    for (i, el) in children.iter().enumerate() {
        let same = |j: Option<usize>| j.and_then(|j| children.get(j)).is_some_and(|c| c.name == el.name);
        let follows = same(i.checked_sub(1));
        last = if follows { last + 1 } else { 0 };
        let holder = el.holder.as_ref().unwrap_or(&el.property);
        let count = if follows || same(Some(i + 1)) {
            Some(last)
        } else if holder.definition.base_max.as_deref() != Some("1") {
            Some(0)
        } else {
            None
        };
        let step = choice_step(context, el).filter(|_| el.property.name().ends_with("[x]"));
        let indexed = count.is_some() || (el.special.is_none() && holder.is_list());
        let path = match step {
            // Java puts the index between the name and the type.
            Some(s) if indexed => {
                let (name, of_type) = s.split_once('.').unwrap_or((&s, ""));
                format!("{base}.{name}[{last}].{of_type}")
            }
            Some(s) => format!("{base}.{s}"),
            None if indexed => format!("{base}.{}[{last}]", el.name),
            None => format!("{base}.{}", el.name),
        };
        crate::budget::look_for(path.len());
        crate::budget::push(&mut steps, Step { el: el.clone(), count, path });
    }
    steps
}

/// Abstract types only have the elements they define themselves.
fn is_real_step(path: &str, step: &str) -> bool {
    match path {
        "Element" => matches!(step, "id" | "extension"),
        "BackboneElement" | "BackboneType" => step == "modifierExtension",
        "Resource" => matches!(step, "id" | "meta" | "implicitRules" | "language"),
        "DomainResource" => {
            matches!(step, "text" | "contained" | "extension" | "modifierExtension")
        }
        _ => true,
    }
}

/// How Java names the reason a resource is nested, in messages.
pub fn special_name(special: Option<Special>) -> &'static str {
    match special {
        Some(Special::BundleEntry) => "entry",
        Some(Special::BundleOutcome) => "outcome",
        Some(Special::BundleIssues) => "issues",
        Some(Special::Contained) => "contained",
        Some(Special::Parameter) => "parameter",
        Some(Special::Logical) => "logical",
        None => "??",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abstract_types_limit_logical_paths() {
        assert!(is_real_step("Element", "extension") && !is_real_step("Element", "code"));
        assert!(is_real_step("DomainResource", "text") && !is_real_step("Resource", "text"));
        assert!(is_real_step("Patient", "anything"));
    }
}
