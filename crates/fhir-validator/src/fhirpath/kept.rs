//! Parts of expressions that only depend on the resource, such as `%rootResource.contained.id`. An invariant asks for them again
//! for each element, so they are worked out once for a resource and kept.

use super::engine::Focus;
use super::eval::{Items, Log};
use super::index::Index;
use super::item::Item;
use super::node::{Constant, Expression, Function, Id, Kind, Node, Operation};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Which of the resources something depends on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Uses {
    resource: bool,
    root: bool,
}

impl Uses {
    fn and(self, other: Uses) -> Uses {
        Uses { resource: self.resource || other.resource, root: self.root || other.root }
    }
}

/// The part that starts at a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub last: Id,
    uses: Uses,
}

/// Marks where such parts start.
pub(super) fn mark(nodes: &mut [Node]) {
    for id in 0..nodes.len() {
        // Nothing else starts with a resource.
        if !matches!(nodes[id].kind, Kind::Constant(_) | Kind::Group(_)) {
            continue;
        }
        nodes[id].part = chain(nodes, id, false).filter(|p| {
            let is_only_resource = p.last == id && matches!(nodes[id].kind, Kind::Constant(_));
            p.uses != Uses::default() && !is_only_resource
        });
    }
    // What is evaluated once within another part does not have to be kept as well.
    for id in 0..nodes.len() {
        if let Some(part) = nodes[id].part {
            clear_within(nodes, id, part.last);
        }
    }
}

fn clear_within(nodes: &mut [Node], first: Id, last: Id) {
    let mut next = Some(first);
    while let Some(id) = next {
        let once: Vec<Id> = match &nodes[id].kind {
            Kind::Group(group) => vec![*group],
            Kind::Function { function, parameters, .. } if !is_on_each(*function) => parameters.clone(),
            _ => Vec::new(),
        };
        for start in once {
            let mut operand = Some(start);
            while let Some(o) = operand {
                if let Some(part) = nodes[o].part.take() {
                    clear_within(nodes, o, part.last);
                }
                operand = nodes[o].next;
            }
        }
        next = nodes[id].inner.filter(|_| id != last);
    }
}

/// Whether the parameters are evaluated on each item.
fn is_on_each(function: Function) -> bool {
    matches!(function, Function::Where | Function::Select | Function::All | Function::Exists)
}

/// How far the value of a chain only depends on the resource, or, with `on_item`, also on the item that a parameter is evaluated on.
fn chain(nodes: &[Node], id: Id, on_item: bool) -> Option<Part> {
    let mut uses = match &nodes[id].kind {
        Kind::Constant(Constant::Named(name)) => match name.as_str() {
            "%resource" => Uses { resource: true, root: false },
            "%rootResource" => Uses { resource: false, root: true },
            _ => return None,
        },
        Kind::Constant(_) | Kind::Unary => Uses::default(),
        Kind::Group(group) => operands(nodes, *group, on_item)?,
        Kind::Name(name) if on_item && !matches!(name.as_str(), "$total" | "$index") => Uses::default(),
        Kind::Function { .. } if on_item => step(nodes, id, on_item)?,
        _ => return None,
    };
    let mut last = id;
    while let Some(next) = nodes[last].inner {
        let Some(more) = step(nodes, next, on_item) else { break };
        uses = uses.and(more);
        last = next;
    }
    Some(Part { last, uses })
}

/// The same for a whole group or parameter.
fn operands(nodes: &[Node], id: Id, on_item: bool) -> Option<Uses> {
    let whole = |id| chain(nodes, id, on_item).filter(|p| nodes[p.last].inner.is_none()).map(|p| p.uses);
    let mut uses = whole(id)?;
    let mut last = id;
    while let (Some(operation), Some(next)) = (nodes[last].operation, nodes[last].next) {
        match operation {
            Operation::MemberOf => return None,
            // Here follows the name of a type.
            Operation::Is | Operation::As => {}
            _ => uses = uses.and(whole(next)?),
        }
        last = next;
    }
    Some(uses)
}

/// The same for one step. Functions that ask the host, or for the time, are not among them.
fn step(nodes: &[Node], id: Id, on_item: bool) -> Option<Uses> {
    use Function::*;
    let Kind::Function { function, parameters, .. } = &nodes[id].kind else {
        return matches!(nodes[id].kind, Kind::Name(_)).then(Uses::default);
    };
    let on_item = match function {
        f if is_on_each(*f) => true,
        // The parameter is the name of a type.
        As | OfType | Is => return Some(Uses::default()),
        Empty | Not | IsDistinct | Distinct | Count | Single | First | Last | Tail | Children | Descendants | HasValue
        | Lower | Upper | ToChars | Length | Trim | Union | Combine | Intersect | Exclude | Item | Skip | Take | SubsetOf
        | SupersetOf | StartsWith | EndsWith | Contains | Substring | IndexOf | Trace => on_item,
        _ => return None,
    };
    parameters.iter().try_fold(Uses::default(), |uses, p| Some(uses.and(operands(nodes, *p, on_item)?)))
}

/// The value of a part.
pub struct Known {
    pub items: Items,
    /// What `trace()` records each time.
    pub log: Log,
    pub index: OnceCell<Index>,
}

struct Value {
    /// So that no other expression gets the address.
    _nodes: Arc<[Node]>,
    resource: Option<Item>,
    root: Option<Item>,
    known: Rc<Known>,
}

/// Values of parts, each for the resource that it was asked for last. They belong to one engine.
#[derive(Default)]
pub struct Kept {
    /// By the address of the expression, and the node.
    values: RefCell<HashMap<(usize, Id), Value>>,
}

impl Kept {
    pub fn clear(&self) {
        self.values.take();
    }

    pub(super) fn get(&self, e: &Expression, id: Id, focus: &Focus) -> Option<Rc<Known>> {
        let uses = e[id].part?.uses;
        let values = self.values.borrow();
        let value = values.get(&(e.nodes.as_ptr() as usize, id))?;
        let is_it = (!uses.resource || is_same(&value.resource, &focus.resource)) && (!uses.root || is_same(&value.root, &focus.root));
        is_it.then(|| value.known.clone())
    }

    pub(super) fn keep(&self, e: &Expression, id: Id, focus: &Focus, known: Rc<Known>) {
        let (resource, root) = (focus.resource.clone(), focus.root.clone());
        let value = Value { _nodes: e.nodes.clone(), resource, root, known };
        self.values.borrow_mut().insert((e.nodes.as_ptr() as usize, id), value);
    }
}

fn is_same(a: &Option<Item>, b: &Option<Item>) -> bool {
    match (a, b) {
        (Some(Item::Element(a)), Some(Item::Element(b))) => a.is_same(b),
        (Some(Item::Object(a)), Some(Item::Object(b))) => Arc::ptr_eq(a, b),
        _ => false,
    }
}
