//! An expression constraint as a portable FHIR ValueSet: includes and excludes of SNOMED CT
//! with standard filters only, combined through contained value sets. docs/ecl.md has the table.
//!
//! The compile goes through [`Node`], a set algebra (all concepts, listed concepts, a
//! conjunction of filters, AND, OR, MINUS), which is flattened and then written as compose: OR
//! is several includes, AND one include (its operands' filters, and `valueSet` for the other
//! operands), MINUS an exclude. What the standard SNOMED CT filters cannot say (an operator on a
//! set, parents, top and bottom, member of, refinements, dotted attributes, description and
//! concept filters, history supplements, alternate identifiers) is a `constraint` filter whose
//! value is the smallest expression that says it, written in canonical brief syntax
//! ([`crate::ast`]'s `Display`): compiling that text gives that same filter again. An operand
//! that cannot be written in place (an OR or MINUS inside an AND, listed concepts in an AND) is
//! a contained value set, named `e1`, `e2`, ... in the order first written, and one value set is
//! written once however often it is used.
use crate::ast::*;
use crate::{Error, ErrorKind, SNOMED};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

/// A set of concepts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Node {
    /// every concept (`*`)
    All,
    /// these concepts (an include's `concept` list)
    Concepts(Vec<String>),
    /// the concepts every filter selects (one or more)
    Clause(Vec<Leaf>),
    And(Vec<Node>),
    Or(Vec<Node>),
    Minus(Box<Node>, Box<Node>),
}

/// A filter of an include.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Leaf {
    property: &'static str,
    op: &'static str,
    value: String,
}

fn leaf(property: &'static str, op: &'static str, value: impl Into<String>) -> Node {
    Node::Clause(vec![Leaf {
        property,
        op,
        value: value.into(),
    }])
}
fn concept(id: &str) -> Node {
    Node::Concepts(vec![id.to_owned()])
}
/// The `constraint` filter of an expression that the standard filters cannot say.
fn constraint(e: &Expr) -> Node {
    leaf("constraint", "=", e.to_string())
}
fn sub_of(focus: Focus) -> Sub {
    Sub {
        op: None,
        focus,
        filters: vec![],
        history: None,
    }
}
/// An expression as a focus (its brackets left out when it is a focus itself).
fn as_focus(e: Expr) -> Focus {
    match e {
        Expr::Sub(s) if s.op.is_none() && s.filters.is_empty() && s.history.is_none() => s.focus,
        e => Focus::Nested(Box::new(e)),
    }
}

pub(crate) struct Compiler;

impl Compiler {
    pub(crate) fn expr(&self, e: &Expr) -> Result<Node, Error> {
        Ok(match e {
            Expr::Sub(s) => self.sub(s)?,
            Expr::Refined(s, r) => {
                let mut parts = vec![self.sub(s)?];
                refinement_parts(r, &mut parts);
                Node::And(parts)
            }
            Expr::And(v) => Node::And(v.iter().map(|e| self.expr(e)).collect::<Result<_, _>>()?),
            Expr::Or(v) => Node::Or(v.iter().map(|e| self.expr(e)).collect::<Result<_, _>>()?),
            Expr::Minus(a, b) => Node::Minus(Box::new(self.expr(a)?), Box::new(self.expr(b)?)),
            // (the focus and every step: an attribute's targets have no standard filter)
            Expr::Dotted(..) => constraint(e),
        })
    }

    fn sub(&self, s: &Sub) -> Result<Node, Error> {
        if s.history.is_some() {
            // (the supplement takes the whole set before it)
            let base = Sub {
                history: None,
                ..s.clone()
            };
            // (a field selection of rows is refused, wherever it is)
            self.apply(base.op, &base.focus)?;
            return Ok(constraint(&Expr::Sub(Sub {
                history: s.history.clone(),
                ..sub_of(as_focus(Expr::Sub(base)))
            })));
        }
        let mut n = self.apply(s.op, &s.focus)?;
        for block in &s.filters {
            let mut parts = vec![n];
            match block {
                FilterBlock::Description(_) => parts.push(constraint(&Expr::Sub(Sub {
                    filters: vec![block.clone()],
                    ..sub_of(Focus::Wildcard)
                }))),
                FilterBlock::Concept(conjuncts) => {
                    for c in conjuncts {
                        parts.push(constraint(&Expr::Sub(Sub {
                            filters: vec![FilterBlock::Concept(vec![c.clone()])],
                            ..sub_of(Focus::Wildcard)
                        })));
                    }
                }
            }
            n = Node::And(parts);
        }
        Ok(n)
    }

    fn focus(&self, f: &Focus) -> Result<Node, Error> {
        Ok(match f {
            Focus::Concept(id) => concept(id),
            Focus::Wildcard => Node::All,
            Focus::Alt(_) => constraint(&Expr::Sub(sub_of(f.clone()))),
            Focus::Nested(e) => self.expr(e)?,
            Focus::MemberOf { fields, .. } => {
                if let Some(sel) = fields
                    && !matches!(sel, FieldSelection::Names(n) if n.len() == 1)
                {
                    return Err(Error {
                        kind: ErrorKind::Unsupported,
                        position: 0,
                        message: "selecting more than one reference set field (or all of them) gives rows, not concepts, which a value set cannot hold".into(),
                    });
                }
                constraint(&Expr::Sub(sub_of(f.clone())))
            }
        })
    }

    /// A constraint operator applied to a focus (`None`: the focus itself).
    fn apply(&self, op: Option<HierOp>, f: &Focus) -> Result<Node, Error> {
        let n = self.focus(f)?;
        let Some(op) = op else { return Ok(n) };
        if let Some(id) = single_concept(&n) {
            let id = id.to_owned();
            return Ok(match op {
                HierOp::DescendantOrSelfOf => leaf("concept", "is-a", id),
                HierOp::DescendantOf => leaf("concept", "descendent-of", id),
                HierOp::ChildOf => leaf("concept", "child-of", id),
                HierOp::ChildOrSelfOf => {
                    Node::Or(vec![concept(&id), leaf("concept", "child-of", id)])
                }
                // (`generalizes` with the concept itself, and without it: whichever a server
                // takes it to be, as FHIR has it or as FHIRsmith's SNOMED CT does)
                HierOp::AncestorOrSelfOf => {
                    Node::Or(vec![concept(&id), leaf("concept", "generalizes", id)])
                }
                HierOp::AncestorOf => Node::Minus(
                    Box::new(leaf("concept", "generalizes", id.clone())),
                    Box::new(concept(&id)),
                ),
                HierOp::ParentOf => constraint(&parents(&id)),
                HierOp::ParentOrSelfOf => Node::Or(vec![concept(&id), constraint(&parents(&id))]),
                HierOp::Top | HierOp::Bottom => concept(&id),
            });
        }
        if n == Node::All && matches!(op, HierOp::DescendantOrSelfOf | HierOp::AncestorOrSelfOf) {
            return Ok(Node::All);
        }
        Ok(constraint(&Expr::Sub(Sub {
            op: Some(op),
            ..sub_of(f.clone())
        })))
    }
}

fn parents(id: &str) -> Expr {
    Expr::Sub(Sub {
        op: Some(HierOp::ParentOf),
        ..sub_of(Focus::Concept(id.to_owned()))
    })
}

/// A `constraint` filter `* : conjunct` for each conjunct of a refinement.
fn refinement_parts(r: &Refinement, out: &mut Vec<Node>) {
    match r {
        Refinement::And(items) => items.iter().for_each(|i| refinement_parts(i, out)),
        r => out.push(constraint(&Expr::Refined(
            sub_of(Focus::Wildcard),
            Box::new(r.clone()),
        ))),
    }
}

/// The concept a node is when it is exactly one listed concept.
fn single_concept(n: &Node) -> Option<&str> {
    match n {
        Node::Concepts(v) if v.len() == 1 => Some(&v[0]),
        _ => None,
    }
}

/// Flatten nested ANDs and ORs and drop `*` from an AND.
fn simplify(n: Node) -> Node {
    match n {
        Node::And(parts) => {
            let mut out = vec![];
            for p in parts {
                match simplify(p) {
                    Node::And(inner) => out.extend(inner),
                    Node::All => {}
                    other => out.push(other),
                }
            }
            match out.len() {
                0 => Node::All,
                1 => out.pop().unwrap(),
                _ => Node::And(out),
            }
        }
        Node::Or(parts) => {
            let mut out = vec![];
            for p in parts {
                match simplify(p) {
                    Node::Or(inner) => out.extend(inner),
                    other => out.push(other),
                }
            }
            if out.len() == 1 {
                out.pop().unwrap()
            } else {
                Node::Or(out)
            }
        }
        Node::Minus(a, b) => Node::Minus(Box::new(simplify(*a)), Box::new(simplify(*b))),
        other => other,
    }
}

/// Writes nodes as compose, collecting the contained value sets.
pub(crate) struct Writer {
    contained: Vec<Value>,
    ids: HashMap<String, String>,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Writer {
            contained: vec![],
            ids: HashMap::new(),
        }
    }

    /// The whole value set.
    pub(crate) fn value_set(mut self, root: Node) -> Value {
        let compose = self.compose(&simplify(root));
        let mut vs = Map::new();
        vs.insert("resourceType".into(), json!("ValueSet"));
        vs.insert("status".into(), json!("active"));
        if !self.contained.is_empty() {
            vs.insert("contained".into(), Value::Array(self.contained));
        }
        vs.insert("compose".into(), compose);
        Value::Object(vs)
    }

    fn compose(&mut self, n: &Node) -> Value {
        let (include, exclude) = self.parts(n);
        let mut c = Map::new();
        c.insert("include".into(), Value::Array(include));
        if !exclude.is_empty() {
            c.insert("exclude".into(), Value::Array(exclude));
        }
        Value::Object(c)
    }

    /// A node as includes and excludes. (Only a MINUS has excludes, so whether an operand
    /// needs a value set of its own is known without writing it.)
    fn parts(&mut self, n: &Node) -> (Vec<Value>, Vec<Value>) {
        match n {
            Node::Or(items) => {
                let mut include = vec![];
                for i in items {
                    if matches!(i, Node::Minus(..)) {
                        include.push(json!({"valueSet":[self.reference(i)]}));
                    } else {
                        include.extend(self.parts(i).0);
                    }
                }
                (include, vec![])
            }
            Node::Minus(a, b) => {
                let (include, mut exclude) = self.parts(a);
                if matches!(**b, Node::Minus(..)) {
                    exclude.push(json!({"valueSet":[self.reference(b)]}));
                } else {
                    exclude.extend(self.parts(b).0);
                }
                (include, exclude)
            }
            other => (vec![self.include(other)], vec![]),
        }
    }

    /// A node as one include. An AND is its operands' filters and the value sets of its other
    /// operands, unless its last operand is not filters: then every operand is a value set,
    /// in order (the last operand gives an AND its order).
    fn include(&mut self, n: &Node) -> Value {
        match n {
            Node::All => json!({ "system": SNOMED }),
            Node::Concepts(codes) => {
                let concepts: Vec<Value> = codes.iter().map(|c| json!({ "code": c })).collect();
                json!({ "system": SNOMED, "concept": concepts })
            }
            Node::Clause(leaves) => {
                let filters: Vec<Value> = leaves.iter().map(write_leaf).collect();
                json!({ "system": SNOMED, "filter": filters })
            }
            Node::And(parts) => {
                let last_is_clause = matches!(parts.last(), Some(Node::Clause(_)));
                let mut filters = vec![];
                let mut sets = vec![];
                for p in parts {
                    match p {
                        Node::Clause(leaves) if last_is_clause => {
                            filters.extend(leaves.iter().map(write_leaf))
                        }
                        other => sets.push(Value::String(self.reference(other))),
                    }
                }
                let mut inc = Map::new();
                if !filters.is_empty() {
                    inc.insert("system".into(), json!(SNOMED));
                    inc.insert("filter".into(), Value::Array(filters));
                }
                if !sets.is_empty() {
                    inc.insert("valueSet".into(), Value::Array(sets));
                }
                Value::Object(inc)
            }
            other => json!({"valueSet":[self.reference(other)]}),
        }
    }

    /// `#id` of the contained value set that is this node (written once).
    fn reference(&mut self, n: &Node) -> String {
        let compose = self.compose(&simplify(n.clone()));
        let key = compose.to_string();
        if let Some(id) = self.ids.get(&key) {
            return format!("#{id}");
        }
        let id = format!("e{}", self.contained.len() + 1);
        self.ids.insert(key, id.clone());
        self.contained.push(json!({
            "resourceType": "ValueSet",
            "id": id,
            "status": "active",
            "compose": compose,
        }));
        format!("#{id}")
    }
}

fn write_leaf(l: &Leaf) -> Value {
    json!({"property": l.property, "op": l.op, "value": l.value})
}
