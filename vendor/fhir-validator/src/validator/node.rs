//! A handle on an element of a tree, with Java's ways of reaching related elements.

use crate::context::Context;
use crate::convert::{choices, Release};
use crate::element::{Element, Id, Special, Tree};
use crate::fhirpath::Item;
use crate::json::{Kind, Node};
use crate::tree;
use crate::validator::specials::typed::whole_number;
use std::collections::HashMap;
use std::sync::Arc;

/// An element of the content being validated.
#[derive(Clone)]
pub struct El {
    pub tree: Arc<Tree>,
    pub id: Id,
}

/// Identifies an element among all trees of a validator, which keeps them alive.
pub type Key = (usize, Id);

/// What Java stores on elements as user data.
pub type ByElement<T> = HashMap<Key, T>;

impl std::ops::Deref for El {
    type Target = Element;
    fn deref(&self) -> &Element {
        &self.tree[self.id]
    }
}

impl PartialEq for El {
    fn eq(&self, other: &El) -> bool {
        self.key() == other.key()
    }
}

impl std::fmt::Debug for El {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} at {}", self.name, self.path)
    }
}

impl El {
    pub fn root(tree: Arc<Tree>) -> El {
        El { tree, id: 0 }
    }

    pub fn at(&self, id: Id) -> El {
        El { tree: self.tree.clone(), id }
    }

    pub fn key(&self) -> Key {
        (Arc::as_ptr(&self.tree) as usize, self.id)
    }

    pub fn item(&self) -> Item {
        Item::element(self.tree.clone(), self.id)
    }

    pub fn parent(&self) -> Option<El> {
        self.parent.map(|id| self.at(id))
    }

    /// The enclosing elements, nearest first.
    pub fn ancestors(&self) -> impl Iterator<Item = El> {
        std::iter::successors(self.parent(), El::parent)
    }

    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    pub fn all_children(&self) -> impl Iterator<Item = El> + '_ {
        self.children.iter().map(|id| self.at(*id))
    }

    /// Children with exactly this name. When there are more than 20, Java uses an index in which
    /// choices do not have their type in the name.
    pub fn children_named(&self, name: &str) -> Vec<El> {
        let indexed = self.children.len() > 20;
        let is_named = |c: &Element| match c.property.name().strip_suffix("[x]").filter(|_| indexed) {
            Some(base) => base == name,
            None => c.name == name,
        };
        self.tree.children_where(self.id, is_named).map(|id| self.at(id)).collect()
    }

    /// The child with this name, or the choice child whose name without its type this is.
    pub fn child(&self, name: &str) -> Option<El> {
        let is_it = |c: &Element| {
            c.name == name
                || (c.name.starts_with(name)
                    && c.property.definition.tail().strip_suffix("[x]") == Some(name))
        };
        self.tree.children_where(self.id, is_it).next().map(|id| self.at(id))
    }

    pub fn has_child(&self, name: &str) -> bool {
        self.child(name).is_some()
    }

    /// The value of a primitive child.
    pub fn text(&self, name: &str) -> Option<String> {
        self.child(name)?.value.clone()
    }

    /// The value of a primitive child, if there is anything in it: Java's `noString` takes an empty one for absent.
    pub fn stated(&self, name: &str) -> Option<String> {
        self.text(name).filter(|v| !v.is_empty())
    }

    /// The first of several children that has a value.
    pub fn first_text(&self, names: &[&str]) -> Option<String> {
        names.iter().find_map(|n| self.text(n))
    }

    /// The `id` child.
    pub fn id_text(&self) -> Option<String> {
        self.text("id")
    }

    /// The element's type, or an empty string if that cannot be told.
    pub fn fhir_type(&self, context: &Context) -> String {
        Element::fhir_type(self, context).ok().flatten().unwrap_or_default()
    }

    pub fn is_resource(&self, context: &Context) -> bool {
        self.property.is_resource(context)
    }

    pub fn is_contained(&self) -> bool {
        self.special == Some(Special::Contained)
    }

    /// Extensions with this URL, not counting modifier extensions.
    pub fn extensions(&self, url: &str) -> Vec<El> {
        let mut found = self.children_named("extension");
        found.retain(|e| e.text("url").as_deref() == Some(url));
        found
    }

    pub fn extension(&self, url: &str) -> Option<El> {
        let mut all = self.tree.children_where(self.id, |e| e.name == "extension").map(|id| self.at(id));
        all.find(|e| e.text("url").as_deref() == Some(url))
    }

    pub fn has_extension(&self, url: &str) -> bool {
        self.extension(url).is_some()
    }

    /// The first extension with any of these URLs; the first URL that is present decides.
    pub fn any_extension(&self, urls: &[&str]) -> Option<El> {
        urls.iter().find_map(|u| self.extension(u))
    }

    /// The primitive `value[x]` of an extension.
    pub fn extension_text(&self, url: &str) -> Option<String> {
        self.extension(url)?.text("value")
    }

    /// The children that Java's typed parser for a version sees. Of a choice with several types that is only one: in
    /// JSON the first in the order in which the parser looks for them, and in XML, for which there is no `release`, the last.
    pub fn typed_children(&self, release: Option<Release>) -> Vec<El> {
        let all: Vec<El> = self.all_children().collect();
        let choice = |(i, c): (usize, &El)| {
            let path = &c.property.definition.path;
            let name = path.rsplit('.').next().and_then(|n| n.strip_suffix("[x]"))?;
            let suffix = c.name.strip_prefix(name)?;
            Some((path.clone(), release.map_or(usize::MAX - i, |r| choices::rank(suffix, r))))
        };
        let ranks: Vec<_> = all.iter().enumerate().map(choice).collect();
        let is_seen = |i: usize| {
            let Some((path, rank)) = &ranks[i] else { return true };
            !ranks.iter().flatten().any(|(p, r)| p == path && r < rank)
        };
        (0..all.len()).filter(|i| is_seen(*i)).map(|i| all[i].clone()).collect()
    }

    /// The element as JSON, in the form that definitions have, as the typed parser for a version reads it from JSON,
    /// or, without a version, from XML.
    pub fn to_node(&self, context: &Context, release: Option<Release>) -> Node {
        let mut n = tree::object();
        if self.property.holds_resource() {
            tree::set(&mut n, "resourceType", tree::string(&self.fhir_type(context)));
        }
        let mut lists = Vec::new();
        for c in self.typed_children(release) {
            let companion = format!("_{}", c.name);
            let is_primitive = Element::is_primitive(&c, context).unwrap_or(false);
            let (value, extra) = if is_primitive {
                // Java's class for ids takes one of spaces for none. The later parsers have a string for those of elements.
                let is_string = c.name == "id" && release.is_some_and(|r| r > Release::R4) && !self.property.holds_resource();
                let is_none = |v: &&str| c.fhir_type(context) == "id" && !is_string && v.trim().is_empty();
                let value = c.primitive_value().as_deref().filter(|v| !is_none(v)).map(|v| match c.fhir_type(context).as_str() {
                    "boolean" => tree::boolean(v.trim() == "true"),
                    "integer" | "positiveInt" | "unsignedInt" => {
                        whole_number(v, true).map_or_else(|_| tree::number(v), tree::number)
                    }
                    "decimal" => tree::number(v),
                    _ => tree::string(v),
                });
                // From R4, an id without a value is none for Java, whatever else is there.
                let is_old = release.is_some_and(|r| r < Release::R4);
                let is_kept = value.is_some() || c.is_in_list() || is_old || c.fhir_type(context) != "id";
                (value, (is_kept && c.has_children()).then(|| c.to_node(context, release)))
            } else {
                // Java writes objects with nothing in them as `null` in lists, and leaves them out otherwise.
                ((c.has_children() || c.property.holds_resource()).then(|| c.to_node(context, release)), None)
            };
            if c.is_in_list() {
                let index = n.get(&c.name).and_then(Node::as_array).map_or(0, <[Node]>::len);
                let null = || Node { kind: Kind::Null, ..tree::object() };
                if extra.is_some() || n.get(&companion).is_some() {
                    let list = tree::list_mut(&mut n, &companion);
                    list.resize_with(index, null);
                    list.push(extra.unwrap_or_else(null));
                }
                tree::list_mut(&mut n, &c.name).push(value.unwrap_or_else(null));
                if is_primitive && !lists.contains(&c.name) {
                    lists.push(c.name.clone());
                }
            } else {
                value.into_iter().for_each(|v| tree::set(&mut n, &c.name, v));
                extra.into_iter().for_each(|e| tree::set(&mut n, &companion, e));
            }
        }
        // Java leaves out a list of simple values in which none is.
        for name in lists {
            if n.list(&name).iter().all(|v| v.kind == Kind::Null) {
                tree::remove(&mut n, &name);
            }
        }
        n
    }
}
