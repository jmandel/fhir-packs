//! Elements while a snapshot is being made: shared, mutable JSON with the generator's notes.

use crate::definitions::{parse_max, working_code, ElementDefinition};
use crate::json::Node;
use crate::tree::{self, Primitive};
use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

pub type El = Rc<Element>;

pub struct Element {
    node: RefCell<Node>,
    /// The generator added the slicing here, so it may raise the minimum to fit the slices.
    pub auto_added_slicing: Cell<bool>,
    /// Constrains a slice inherited from the base, so an extension's own documentation is kept.
    pub inherited_slice: Cell<bool>,
    /// For a differential element: the snapshot element made from it.
    pub result: RefCell<Option<El>>,
    /// For a differential element: an error about it was reported already.
    pub error_reported: Cell<bool>,
    /// Markdown as it was before its links were made absolute, by element name.
    pub original_text: RefCell<HashMap<&'static str, String>>,
}

impl Element {
    pub fn new(node: Node) -> El {
        Rc::new(Element {
            node: RefCell::new(node),
            auto_added_slicing: Cell::new(false),
            inherited_slice: Cell::new(false),
            result: RefCell::new(None),
            error_reported: Cell::new(false),
            original_text: RefCell::default(),
        })
    }

    pub fn from_definition(definition: &ElementDefinition) -> El {
        let el = Element::new(definition.source.clone());
        el.auto_added_slicing.set(definition.auto_added_slicing);
        el
    }

    /// A copy with the same notes, except for where it was used.
    pub fn duplicate(&self) -> El {
        let el = Element::new(self.node().clone());
        el.auto_added_slicing.set(self.auto_added_slicing.get());
        *el.original_text.borrow_mut() = self.original_text.borrow().clone();
        el
    }

    pub fn into_definition(self: &Rc<Self>) -> Arc<ElementDefinition> {
        let mut definition = ElementDefinition::read(self.node().clone());
        definition.auto_added_slicing = self.auto_added_slicing.get();
        Arc::new(definition)
    }

    pub fn node(&self) -> Ref<'_, Node> {
        self.node.borrow()
    }

    pub fn edit(&self) -> RefMut<'_, Node> {
        self.node.borrow_mut()
    }

    pub fn path(&self) -> String {
        path(&self.node()).to_string()
    }

    pub fn has_path(&self) -> bool {
        text(&self.node(), "path").is_some()
    }

    pub fn id(&self) -> Option<String> {
        text(&self.node(), "id")
    }

    /// The id, or the path if there is none, for messages.
    pub fn describe(&self) -> String {
        self.id().unwrap_or_else(|| self.path())
    }

    pub fn slice_name(&self) -> Option<String> {
        text(&self.node(), "sliceName")
    }

    /// Whether it is a slice for Java, even if the name has no value, but only an id or extensions.
    pub fn has_slice_name(&self) -> bool {
        self.has("sliceName")
    }

    /// Gives it the name of a slice. A name without a value is none.
    pub fn set_slice_name(&self, name: Option<&str>) {
        match name {
            Some(name) => self.set_text("sliceName", name),
            None => self.remove("sliceName"),
        }
    }

    pub fn has(&self, name: &str) -> bool {
        tree::has(&self.node(), name)
    }

    pub fn has_slicing(&self) -> bool {
        self.has("slicing")
    }

    pub fn set_text(&self, name: &str, value: &str) {
        tree::set_text(&mut self.edit(), name, value);
    }

    pub fn remove(&self, name: &str) {
        tree::remove_element(&mut self.edit(), name);
    }

    pub fn min(&self) -> i32 {
        min(&self.node())
    }

    pub fn set_min(&self, value: i32) {
        tree::set(&mut self.edit(), "min", tree::number(value));
    }

    pub fn max(&self) -> Option<String> {
        text(&self.node(), "max")
    }

    pub fn max_as_int(&self) -> Result<i32, String> {
        parse_max(self.max().as_deref())
    }

    pub fn types(&self) -> Vec<Node> {
        self.node().list("type").to_vec()
    }

    pub fn set_types(&self, types: Vec<Node>) {
        if types.is_empty() {
            tree::remove(&mut self.edit(), "type");
        } else {
            tree::set(&mut self.edit(), "type", tree::array(types));
        }
    }
}

pub fn text(node: &Node, name: &str) -> Option<String> {
    node.get(name)?.primitive_text().filter(|t| !t.is_empty()).map(str::to_string)
}

pub fn path(node: &Node) -> &str {
    node.str_at("path").unwrap_or_default()
}

pub fn min(node: &Node) -> i32 {
    node.get("min").and_then(|n| n.primitive_text()?.parse().ok()).unwrap_or(0)
}

/// `*` and an absent maximum are the largest integer.
pub fn has_types(node: &Node) -> bool {
    !node.list("type").is_empty()
}

pub fn code(type_ref: &Node) -> &str {
    type_ref.str_at("code").unwrap_or_default()
}

pub fn working(type_ref: &Node) -> &str {
    working_code(type_ref).unwrap_or_default()
}

pub fn profiles(type_ref: &Node) -> Vec<Primitive> {
    tree::primitives(type_ref, "profile")
}

pub fn first_profile(type_ref: &Node) -> Option<Primitive> {
    profiles(type_ref).into_iter().next()
}

pub fn has_profile(type_ref: &Node) -> bool {
    tree::has(type_ref, "profile")
}

pub fn type_summary(types: &[Node]) -> String {
    types.iter().filter(|t| tree::has(t, "code")).map(working).collect::<Vec<_>>().join(", ")
}

/// A list of canonicals the way Java prints one.
pub fn print_list(items: &[Primitive]) -> String {
    let items = items.iter().map(|p| format!("CanonicalType[{}]", p.text().unwrap_or("null")));
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

/// Type codes with their targets or profiles, for messages.
pub fn type_code(types: &[Node]) -> String {
    let describe = |t: &Node| {
        let targets = tree::primitives(t, "targetProfile");
        let profiles = profiles(t);
        let suffix = match (targets.is_empty(), profiles.is_empty()) {
            (false, _) => format!("{{{}}}", print_list(&targets)),
            (true, false) => format!("{{{}}}", print_list(&profiles)),
            _ => String::new(),
        };
        format!("{}{suffix}", working(t))
    };
    types.iter().map(describe).collect::<Vec<_>>().join(", ")
}

/// `code{profiles}(targets)`: Java's `toString` for a type.
pub fn type_text(t: &Node) -> String {
    let part = |name: &str, open: char, close: char| match tree::texts(t, name).as_slice() {
        [] => String::new(),
        items => format!("{open}{}{close}", items.join("|")),
    };
    let code = t.str_at("code").unwrap_or("null");
    format!("{code}{}{}", part("profile", '{', '}'), part("targetProfile", '(', ')'))
}

/// The constraints of an element by their keys, for adding others that it does not have yet.
#[derive(Default)]
pub struct Keys {
    /// Those before the first constraint without a key.
    known: HashSet<String>,
    one_has_none: bool,
}

impl Keys {
    pub fn of(element: &Node) -> Keys {
        let mut keys = Keys::default();
        element.list("constraint").iter().for_each(|c| keys.add(c));
        keys
    }

    pub fn add(&mut self, constraint: &Node) {
        match constraint.str_at("key").filter(|k| !k.is_empty()) {
            None => self.one_has_none = true,
            Some(key) if !self.one_has_none => drop(self.known.insert(key.to_string())),
            Some(_) => {}
        }
    }

    /// `ElementDefinition.hasConstraint`, which fails on a constraint without a key, unless it finds the other one before.
    pub fn has(&self, key: Option<&str>) -> Result<bool, String> {
        match key.is_some_and(|k| self.known.contains(k)) {
            false if self.one_has_none => {
                let call = "org.hl7.fhir.model.core.ElementDefinition$ElementDefinitionConstraintComponent.getKey()";
                Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{call}\" is null"))
            }
            found => Ok(found),
        }
    }
}

pub fn tail(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

pub fn url_tail(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

pub fn depth(path: &str) -> usize {
    path.matches('.').count()
}

pub fn without_version(url: &str) -> &str {
    url.split('|').next().unwrap_or(url)
}

pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub fn uncapitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

/// The stem of a choice element's name or path.
pub fn stem(path: &str) -> Option<&str> {
    path.strip_suffix("[x]")
}

/// Whether `path` is below `parent`, which may be a choice named by type in `path`.
pub fn starts_within(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent).is_some_and(|rest| rest.starts_with('.'))
        || stem(parent).is_some_and(|s| path.starts_with(s))
}

pub fn is_child(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent).is_some_and(|rest| rest.starts_with('.'))
}

pub fn is_extension_path(path: &str) -> bool {
    path.ends_with(".extension") || path.ends_with(".modifierExtension")
}

/// `type:path, ... (ordered/rules) "description"`, for messages. An error is what Java stops with where it takes for
/// granted that there is a code.
pub fn summarize_slicing(slicing: &Node) -> Result<String, String> {
    let missing = |code: &str, of: &str| {
        let model = "org.hl7.fhir.model.core.ElementDefinition$";
        format!("Cannot invoke \"{model}{code}.toCode()\" because the return value of \"{model}ElementDefinitionSlicing{of}()\" is null")
    };
    let discriminators = slicing.list("discriminator").iter().map(|d| {
        let kind = text(d, "type").ok_or_else(|| missing("DiscriminatorType", "DiscriminatorComponent.getType"))?;
        // Java shows a path that is missing as `null`.
        Ok(format!("{kind}:{}", d.str_at("path").unwrap_or("null")))
    });
    let mut out = discriminators.collect::<Result<Vec<_>, String>>()?.join(", ") + " (";
    if let Some(ordered) = slicing.get("ordered").and_then(Node::as_bool) {
        out += if ordered { "ordered" } else { "unordered" };
    }
    out += "/";
    if tree::has(slicing, "rules") {
        out += &text(slicing, "rules").ok_or_else(|| missing("SlicingRules", "Component.getRules"))?;
    }
    out += ")";
    if let Some(description) = slicing.str_at("description") {
        out += &format!(" \"{description}\"");
    }
    Ok(out)
}

pub fn make_slicing(kind: &str, path: &str, rules: &str) -> Node {
    let discriminator =
        tree::with(&[("type", tree::string(kind)), ("path", tree::string(path))]);
    tree::with(&[
        ("discriminator", tree::array(vec![discriminator])),
        ("ordered", tree::boolean(false)),
        ("rules", tree::string(rules)),
    ])
}

/// Slicing by the element's own type.
pub fn is_type_slicing(node: &Node) -> bool {
    let Some(slicing) = node.get("slicing") else { return false };
    matches!(slicing.list("discriminator"), [d]
        if d.str_at("type") == Some("type") && d.str_at("path") == Some("$this"))
}

/// The order in which a Java `HashSet` returns strings, for messages that print one.
pub fn hash_order(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for item in items {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    let mut buckets = 16;
    while unique.len() * 4 > buckets * 3 {
        buckets *= 2;
    }
    let bucket = |s: &String| {
        let hash = s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c.into()));
        ((hash as u32 ^ (hash as u32 >> 16)) as usize) & (buckets - 1)
    };
    unique.sort_by_key(bucket);
    unique
}

#[test]
fn orders_like_a_hash_set() {
    let order = |s: &str| hash_order(s.split(' ').map(str::to_string)).join(" ");
    // As printed by Java.
    assert_eq!(order("string code uri boolean Quantity"), "code boolean string Quantity uri");
    let nine = "a b Reference CodeableConcept dateTime Period Age Range string";
    assert_eq!(order(nine), "dateTime a b string Reference Period Range Age CodeableConcept");
}
