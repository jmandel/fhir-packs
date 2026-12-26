//! `DefinitionNavigator`, for differentials: a tree of elements with their slices.

use super::element::*;
use super::engine::Engine;
use crate::definitions::StructureDefinition;
use crate::json::Node;
use crate::{msg, tree};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

type Elements = Rc<Vec<El>>;

pub struct Nav {
    elements: Elements,
    index: usize,
    /// The element at `index` is the one meant, not just the first one after it.
    matches: bool,
    path: String,
    /// Go into the definitions of types where the differential has no more content.
    follow_types: bool,
    level: usize,
    children: OnceCell<Vec<Rc<Nav>>>,
    slices: RefCell<Vec<Rc<Nav>>>,
    /// Slices by type that have a path of their own, such as `valueString`.
    type_slicing: OnceCell<Node>,
    /// The type that such a path implies.
    pub implied_type: OnceCell<String>,
}

/// Differentials this deep are taken to be endless, as in Java.
const LEVEL_LIMIT: usize = 20;

impl Nav {
    pub fn root(type_name: &str, elements: &[El]) -> Rc<Nav> {
        let matches = elements.first().is_some_and(|e| e.path() == type_name);
        Nav::new(&Rc::new(elements.to_vec()), 0, matches, type_name.to_string(), false, 0)
    }

    fn new(
        elements: &Elements,
        index: usize,
        matches: bool,
        path: String,
        follow_types: bool,
        level: usize,
    ) -> Rc<Nav> {
        Rc::new(Nav {
            elements: elements.clone(),
            index,
            matches,
            path,
            follow_types,
            level,
            children: OnceCell::new(),
            slices: RefCell::default(),
            type_slicing: OnceCell::new(),
            implied_type: OnceCell::new(),
        })
    }

    /// The same place, from where types are followed.
    pub fn following_types(&self) -> Rc<Nav> {
        let nav = Nav::new(&self.elements, self.index, self.matches, self.path.clone(), true, 0);
        if let Some(t) = self.implied_type.get() {
            let _ = nav.implied_type.set(t.clone());
        }
        nav
    }

    pub fn current(&self) -> Option<&El> {
        self.elements.get(self.index).filter(|_| self.matches)
    }

    pub fn slicing(&self) -> Option<Node> {
        let own = || self.current().and_then(|c| c.node().get("slicing").cloned());
        self.type_slicing.get().cloned().or_else(own)
    }

    pub fn slices(&self, engine: &Engine) -> Result<Vec<Rc<Nav>>, String> {
        self.children(engine)?;
        Ok(self.slices.borrow().clone())
    }

    pub fn has_slices(&self) -> bool {
        let sliced = self.type_slicing.get().is_some()
            || self.current().is_some_and(|c| c.has_slicing());
        sliced && !self.slices.borrow().is_empty()
    }

    pub fn child(&self, engine: &Engine, name: &str) -> Result<Option<Rc<Nav>>, String> {
        let choice = format!("{name}[x]");
        let is_it = |n: &&Rc<Nav>| {
            let path = n.current().map(|c| c.path()).unwrap_or_default();
            tail(&path) == name || tail(&path).starts_with(&choice)
        };
        Ok(self.children(engine)?.iter().find(is_it).cloned())
    }

    pub fn children(&self, engine: &Engine) -> Result<&Vec<Rc<Nav>>, String> {
        if self.children.get().is_none() {
            let children = self.load(engine)?;
            let _ = self.children.set(children);
        }
        Ok(self.children.get().expect("the children"))
    }

    fn at(&self, index: usize, path: &str) -> Rc<Nav> {
        let path = path.to_string();
        Nav::new(&self.elements, index, true, path, self.follow_types, self.level + 1)
    }

    fn load(&self, engine: &Engine) -> Result<Vec<Rc<Nav>>, String> {
        if self.level > LEVEL_LIMIT {
            return Err(format!("Level limit reached @ {}: {}", self.level, self.path));
        }
        let (start, prefix) = self.content()?;
        let mut children: Vec<Rc<Nav>> = Vec::new();
        let mut last: Option<Rc<Nav>> = None;
        // An element with a choice of types, and its path without `[x]`.
        let mut choice: Option<(Rc<Nav>, String)> = None;
        for i in start..self.elements.len() {
            crate::budget::look();
            let path = self.elements[i].path();
            let Some(rest) = path.strip_prefix(&prefix) else {
                if path.len() < prefix.len() {
                    break;
                }
                continue;
            };
            if rest.contains('.') {
                if last.as_ref().is_none_or(|l| !path.starts_with(&l.path)) {
                    children.push(self.at(i, &path));
                }
                continue;
            }
            let nav = self.at(i, &path);
            last = Some(nav.clone());
            if let Some(master) = children.iter().find(|c| c.path == path) {
                master.slices.borrow_mut().push(nav);
                continue;
            }
            let of_choice = choice.as_ref().and_then(|(c, stem)| Some((c, path.strip_prefix(stem)?)));
            if let Some((choice, suffix)) = of_choice {
                if choice.slices.borrow().is_empty() {
                    let _ = choice.type_slicing.set(make_slicing("type", "$this", "closed"));
                }
                if self.elements[i].types().is_empty() {
                    if let Some(t) = type_for_suffix(engine, suffix)? {
                        let _ = nav.implied_type.set(t);
                    }
                }
                choice.slices.borrow_mut().push(nav);
            } else if self.elements[i].has_slice_name() {
                if rest != "extension" {
                    return Err(msg!("DN_SLICE_NO_DEFINITION", &path));
                }
                let master = self.implied_extension_slicer(&path);
                master.slices.borrow_mut().push(nav);
                children.push(master);
            } else {
                choice = path.strip_suffix("[x]").map(|s| (nav.clone(), s.to_string()));
                children.push(nav);
            }
        }
        let is_reference = self.current().is_some_and(|c| c.has("contentReference"));
        if children.is_empty() && is_reference {
            return Err("What?".into());
        }
        if children.is_empty() && self.follow_types {
            return self.children_of_type(engine);
        }
        Ok(children)
    }

    /// Where the children start, and what their paths start with.
    fn content(&self) -> Result<(usize, String), String> {
        let prefix = format!("{}.", self.path);
        let start = if self.matches { self.index + 1 } else { self.index };
        let walks_in = self.elements.get(start).is_some_and(|e| e.path().starts_with(&prefix));
        let Some(current) = self.current().filter(|c| c.has("contentReference") && !walks_in) else { return Ok((start, prefix)) };
        // JAVA-BUG(property-without-a-value): an id or extensions without the reference are followed. Right would be to take
        // them for none.
        let absent = || "Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"ref\" is null".to_string();
        let reference = text(&current.node(), "contentReference").ok_or_else(absent)?;
        let id = reference.split_once('#').map_or(reference.as_str(), |(_, id)| id).to_string();
        let target = self.elements.iter().position(|e| e.path() == id);
        Ok((target.map_or(0, |t| t + 1), id))
    }

    /// Extensions may be sliced without saying so.
    fn implied_extension_slicer(&self, path: &str) -> Rc<Nav> {
        let slicer = Element::new(tree::with(&[
            ("path", tree::string(path)),
            ("slicing", make_slicing("value", "url", "open")),
        ]));
        let path = path.to_string();
        Nav::new(&Rc::new(vec![slicer]), 0, true, path, self.follow_types, self.level + 1)
    }

    fn children_of_type(&self, engine: &Engine) -> Result<Vec<Rc<Nav>>, String> {
        let types = self.current().map(|c| c.types()).unwrap_or_default();
        let [only] = types.as_slice() else { return Ok(Vec::new()) };
        let sd = match profiles(only).as_slice() {
            [] => engine.context().type_stated(crate::definitions::working_code(only))?,
            [profile] => engine.context().structure_raw(profile.text().unwrap_or_default(), None),
            _ => None,
        };
        let Some(sd) = sd else { return Ok(Vec::new()) };
        let elements: Elements =
            Rc::new(sd.differential.iter().map(|e| Element::from_definition(e)).collect());
        let paths = elements.iter().map(|e| e.path()).enumerate();
        let children = paths.filter(|(_, p)| p.matches('.').count() == 1);
        Ok(children.map(|(i, p)| Nav::new(&elements, i, true, p, true, self.level + 1)).collect())
    }
}

fn type_for_suffix(engine: &Engine, suffix: &str) -> Result<Option<String>, String> {
    for name in [suffix.to_string(), uncapitalize(suffix)] {
        if let Some(sd) = engine.context().type_raw(&name)? {
            return Ok(Some(sd.type_name.clone()));
        }
    }
    Ok(None)
}

/// Adds the elements between those of a differential that it skips.
pub fn fill_gaps(sd: &StructureDefinition, elements: &mut Vec<El>) -> Result<(), String> {
    let type_name = sd.simple_type();
    let make = |path: &str, id: Option<String>| {
        let mut node = tree::with(&[("path", tree::string(path))]);
        if let Some(id) = id {
            tree::set_text(&mut node, "id", &id);
        }
        Element::new(node)
    };
    // Java asks the first path whether it has a dot, and splits the others.
    if let Some(i) = elements.iter().position(|e| !e.has_path()) {
        let call = if i == 0 { "contains(java.lang.CharSequence)" } else { "split(String)" };
        return Err(format!("Cannot invoke \"String.{call}\" because the return value of \"org.hl7.fhir.model.core.ElementDefinition.getPath()\" is null"));
    }
    if elements.first().is_none_or(|e| e.path().contains('.')) {
        elements.insert(0, make(type_name, None));
    }
    let mut i = 1;
    while i < elements.len() {
        crate::budget::look();
        let path = elements[i].path();
        let last = elements[i - 1].path();
        let parts: Vec<&str> = crate::budget::collect(path.split('.'));
        let last: Vec<&str> = crate::budget::collect(last.split('.'));
        let common = parts.iter().zip(&last).take_while(|(a, b)| a == b).count();
        let is_sibling = parts.len() == last.len() && common == parts.len() - 1;
        let is_child = parts.len() == last.len() + 1 && common == last.len();
        if !is_sibling && !is_child {
            let above = (0..i).rev().find(|j| path.starts_with(&format!("{}.", elements[*j].path())));
            let parent = elements[above.unwrap_or(0)].clone();
            let depth = parent.path().split('.').count();
            if above.is_none() && parts.len() > depth + 1 && common <= depth {
                // The first element is of another type. Java adds elements below that one, looks at the same path again, and
                // never comes to an end.
                let hint = format!(" (or be '{type_name}')");
                return Err(msg!("Illegal_path__in_differential_in__must_start_with_", &parent.path(), sd.shown_url(), type_name, hint));
            }
            let id = parent.id().unwrap_or_else(|| "null".into());
            if parts.len() > depth + 1 {
                // Elements further down are added in the next rounds.
                for end in (common..=depth).rev() {
                    let tail = parts.get(depth..=end).unwrap_or_default().join(".");
                    let new = make(&format!("{}.{tail}", parent.path()), Some(format!("{id}.{tail}")));
                    elements.insert(i, new);
                }
            }
        }
        i += 1;
    }
    Ok(())
}
