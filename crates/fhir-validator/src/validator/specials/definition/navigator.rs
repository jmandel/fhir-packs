//! `DefinitionNavigator`, for snapshots: a tree of elements with their slices, which continues into
//! the definitions of types.

use super::super::super::Structure;
use crate::context::Context;
use crate::definitions::ElementDefinition;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Definitions this deep are taken to be endless, as in Java.
const LEVEL_LIMIT: usize = 20;

pub struct Navigator {
    pub structure: Structure,
    index: usize,
    /// Path from where the walk started.
    pub path: String,
    level: Cell<usize>,
    /// The children, and whether they come from this structure rather than from a type.
    children: OnceCell<(Vec<Rc<Navigator>>, bool)>,
    slices: RefCell<Vec<Rc<Navigator>>>,
}

type Result<T> = std::result::Result<T, String>;

fn tail(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

impl Navigator {
    /// The root of a structure, which must have a snapshot.
    pub fn new(structure: &Structure) -> Result<Rc<Navigator>> {
        let first = structure.root_or_none().ok_or("Snapshot required")?;
        if !first.has_path() {
            return Err("Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"p\" is null".into());
        }
        Ok(Navigator::at(structure, 0, first.path.clone()))
    }

    fn at(structure: &Structure, index: usize, path: String) -> Rc<Navigator> {
        Rc::new(Navigator {
            structure: structure.clone(),
            index,
            path,
            level: Cell::new(0),
            children: OnceCell::new(),
            slices: RefCell::default(),
        })
    }

    pub fn current(&self) -> &Arc<ElementDefinition> {
        &self.structure.elements_or_none()[self.index]
    }

    /// Last part of the element's path.
    pub fn name(&self) -> &str {
        self.current().tail()
    }

    pub fn child(&self, context: &Context, name: &str) -> Result<Option<Rc<Navigator>>> {
        let is_it = |n: &&Rc<Navigator>| n.name() == name || n.name().strip_suffix("[x]") == Some(name);
        Ok(self.children(context)?.iter().find(is_it).cloned())
    }

    pub fn children(&self, context: &Context) -> Result<&[Rc<Navigator>]> {
        Ok(&self.loaded(context)?.0)
    }

    /// Whether the structure itself says something about the content of this element.
    pub fn has_inline_children(&self, context: &Context) -> Result<bool> {
        Ok(self.loaded(context)?.1)
    }

    /// Only known once the parent's children have been loaded, which is how one gets here.
    pub fn slices(&self) -> Vec<Rc<Navigator>> {
        self.slices.borrow().clone()
    }

    pub fn is_sliced(&self) -> bool {
        self.current().slicing.is_some()
    }

    pub fn has_slices(&self) -> bool {
        self.is_sliced() && !self.slices.borrow().is_empty()
    }

    fn loaded(&self, context: &Context) -> Result<&(Vec<Rc<Navigator>>, bool)> {
        if self.children.get().is_none() {
            let loaded = self.load(context)?;
            loaded.0.iter().for_each(|n| n.level.set(self.level.get() + 1));
            let _ = self.children.set(loaded);
        }
        Ok(self.children.get().expect("the children"))
    }

    fn load(&self, context: &Context) -> Result<(Vec<Rc<Navigator>>, bool)> {
        let level = self.level.get();
        if level > LEVEL_LIMIT {
            return Err(format!("Level limit reached @ {level}: {}", self.path));
        }
        let elements = self.structure.elements_or_none();
        let current = self.current();
        let mut prefix = format!("{}.", current.path);
        let mut start = self.index + 1;
        let walks_in = elements.get(start).is_some_and(|e| e.path.starts_with(&prefix));
        if let Some(reference) = current.content_reference.as_ref().filter(|_| !walks_in) {
            prefix = reference.split_once('#').map_or(reference.as_str(), |(_, id)| id).to_string();
            start = elements.iter().position(|e| e.path == prefix).map_or(0, |i| i + 1);
        }
        let mut children: Vec<Rc<Navigator>> = Vec::new();
        let mut last: Option<&str> = None;
        for (i, e) in elements.iter().enumerate().skip(start) {
            if !e.has_path() {
                return Err("Cannot invoke \"String.startsWith(String)\" because \"path\" is null".into());
            }
            let Some(rest) = e.path.strip_prefix(&prefix) else {
                if e.path.len() < prefix.len() {
                    break;
                }
                continue;
            };
            let nav = Navigator::at(&self.structure, i, format!("{}.{}", self.path, tail(&e.path)));
            // After a reference the prefix has no final dot, so everything looks like it is deeper.
            if rest.contains('.') {
                if last.is_none_or(|l| !e.path.starts_with(l)) {
                    children.push(nav);
                }
                continue;
            }
            last = Some(&e.path);
            let Some(master) = children.iter().rev().find(|c| c.current().path == e.path) else {
                if e.has_slice_name() {
                    return Err(crate::msg!("DN_SLICE_NO_DEFINITION", &e.path));
                }
                children.push(nav);
                continue;
            };
            let is_extension = matches!(tail(&e.path), "extension" | "modifierExtension");
            if !master.is_sliced() && !is_extension {
                return Err(format!("Found slices with no slicing details at {}", e.path));
            }
            master.slices.borrow_mut().push(nav);
        }
        if children.is_empty() && current.content_reference.is_some() {
            return Err("What?".into());
        }
        if !children.is_empty() {
            return Ok((children, true));
        }
        Ok((self.children_of_type(context), false))
    }

    fn children_of_type(&self, context: &Context) -> Vec<Rc<Navigator>> {
        let [only] = self.current().types.as_slice() else { return Vec::new() };
        let sd = match only.profiles.as_slice() {
            [] => context.fetch_type(&only.code),
            [profile] => context.fetch_structure(profile, None),
            _ => None,
        };
        let Some(sd) = sd else { return Vec::new() };
        let direct = sd.elements_or_none().iter().enumerate().filter(|(_, e)| e.path.matches('.').count() == 1);
        direct.map(|(i, e)| Navigator::at(&sd, i, format!("{}.{}", self.path, tail(&e.path)))).collect()
    }
}
