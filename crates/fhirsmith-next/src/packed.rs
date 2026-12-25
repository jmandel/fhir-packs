//! The concepts of a client-supplied code system held as text (`Packed`), not as a
//! `serde_json::Value` tree.
//!
//! A `Value` object costs about 400 bytes besides its strings (an `IndexMap` of 112-byte
//! entries, its hash table, a separate allocation for every key and string), so a code system
//! of 300,000 concepts sent as 17 MB of JSON held 110 MB as a tree, and as much again once the
//! facts of its concepts were built (task 157). An upload (`Indexed::upload`) is walked once as
//! a tree, as any resource is; then each node of its concept tree is written as the compact
//! JSON text of its own members (its nested `concept` array left out) into one string, and the
//! tree is dropped. A node is parsed back from its text when a request needs it (a fact, a
//! name to rank), and the whole resource is put back together from the texts for a request
//! that reads it whole, member for member as it was read.
use crate::{field, get};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

const NONE: u32 = u32::MAX;

/// The bytes the facts of one packed code system are kept up to (`FactCache`), as
/// `value_bytes` estimates them.
pub(crate) const FACT_CACHE_BYTES: usize = 8 << 20;

/// The nodes of a concept tree (every item of every `concept` array, codeless ones too), in
/// the order a depth-first walk reaches them, as text.
pub(crate) struct Packed {
    /// each node's members but its `concept` array, as compact JSON
    text: String,
    /// by node: where its text starts in `text` (and a last entry: the end)
    starts: Vec<u32>,
    /// by node: the node after its subtree (its first child is the next node, when it has any)
    next: Vec<u32>,
    /// the nodes that have a `concept` array, with that member's position among their
    /// members, by node
    arrays: Vec<(u32, u32)>,
    /// the position of the resource's own `concept` member
    pub(crate) resource_at: usize,
    /// how deeply the concepts nest (1: no concept has concepts)
    pub(crate) depth: usize,
    /// facts made from the texts, the most recently made kept (`fact`)
    facts: Mutex<FactCache>,
}

#[derive(Default)]
struct FactCache {
    kept: HashMap<u32, (Arc<Value>, usize)>,
    queue: VecDeque<u32>,
    bytes: usize,
}

impl Packed {
    /// A flat concept array already written as consecutive compact JSON objects.
    pub(crate) fn flat(text: Vec<u8>, mut starts: Vec<u32>, resource_at: usize) -> Option<Self> {
        let mut text = String::from_utf8(text).ok()?;
        text.shrink_to_fit();
        starts.shrink_to_fit();
        Some(Self {
            text,
            next: (1..starts.len() as u32).collect(),
            starts,
            arrays: Vec::new(),
            resource_at,
            depth: 1,
            facts: Mutex::default(),
        })
    }

    /// The packed form of a resource's `concept` array (which the caller has taken out of the
    /// resource at `resource_at`), and the nodes a walk of the concepts reaches, in order (a
    /// node without a code is passed over with what is nested in it, as
    /// `Indexed::walk_concepts` passes it over); None when the text would not fit 32-bit
    /// offsets.
    pub(crate) fn new(concepts: &[Value], resource_at: usize) -> Option<(Self, Vec<u32>)> {
        let mut packed = Self {
            text: String::new(),
            starts: Vec::new(),
            next: Vec::new(),
            arrays: Vec::new(),
            resource_at,
            depth: 0,
            facts: Mutex::default(),
        };
        let mut text: Vec<u8> = Vec::new();
        // (a node to write, at its depth; or the end of a node's subtree)
        // (a node to write, at its depth, and whether a walk reaches it; or the end of a
        // node's subtree)
        enum Step<'a> {
            Node(&'a Value, usize, bool),
            End(u32),
        }
        let mut walked = Vec::new();
        let mut pending: Vec<Step<'_>> = concepts
            .iter()
            .rev()
            .map(|node| Step::Node(node, 1, true))
            .collect();
        while let Some(step) = pending.pop() {
            let (node, depth, reached) = match step {
                Step::End(id) => {
                    packed.next[id as usize] = packed.next.len() as u32;
                    continue;
                }
                Step::Node(node, depth, reached) => (node, depth, reached),
            };
            let id = packed.next.len() as u32;
            let reached = reached && !field(node, "code").is_empty();
            if reached {
                walked.push(id);
            }
            packed.starts.push(u32::try_from(text.len()).ok()?);
            packed.next.push(NONE);
            packed.depth = packed.depth.max(depth);
            let mut children: &[Value] = &[];
            match node.as_object() {
                Some(members) => {
                    text.push(b'{');
                    let mut first = true;
                    for (at, (key, value)) in members.iter().enumerate() {
                        if key == "concept"
                            && let Value::Array(nested) = value
                        {
                            packed.arrays.push((id, at as u32));
                            children = nested;
                            continue;
                        }
                        if !first {
                            text.push(b',');
                        }
                        first = false;
                        serde_json::to_writer(&mut text, key).ok()?;
                        text.push(b':');
                        serde_json::to_writer(&mut text, value).ok()?;
                    }
                    text.push(b'}');
                }
                None => serde_json::to_writer(&mut text, node).ok()?,
            }
            pending.push(Step::End(id));
            pending.extend(
                children
                    .iter()
                    .rev()
                    .map(|c| Step::Node(c, depth + 1, reached)),
            );
        }
        packed.starts.push(u32::try_from(text.len()).ok()?);
        packed.text = String::from_utf8(text).ok()?;
        packed.text.shrink_to_fit();
        packed.starts.shrink_to_fit();
        packed.next.shrink_to_fit();
        packed.arrays.shrink_to_fit();
        walked.shrink_to_fit();
        Some((packed, walked))
    }
    /// How many nodes there are.
    pub(crate) fn len(&self) -> usize {
        self.next.len()
    }
    /// The text of node `id`.
    pub(crate) fn text(&self, id: u32) -> &str {
        let (a, b) = (self.starts[id as usize], self.starts[id as usize + 1]);
        &self.text[a as usize..b as usize]
    }
    /// Node `id` as it was read, without its nested concepts.
    pub(crate) fn node(&self, id: u32) -> Value {
        crate::json_deep::from_str(self.text(id)).expect("a packed node is JSON")
    }
    /// The node after node `id`'s subtree.
    pub(crate) fn after(&self, id: u32) -> u32 {
        self.next[id as usize]
    }
    /// The nodes of the top level.
    pub(crate) fn roots(&self) -> impl Iterator<Item = u32> + '_ {
        self.siblings_from(0, self.len() as u32)
    }
    /// The children of node `id`.
    pub(crate) fn children(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        self.siblings_from(id + 1, self.after(id))
    }
    fn siblings_from(&self, first: u32, end: u32) -> impl Iterator<Item = u32> + '_ {
        let mut at = first;
        std::iter::from_fn(move || {
            (at < end).then(|| {
                let id = at;
                at = self.after(id);
                id
            })
        })
    }
    /// The position of node `id`'s `concept` array among its members, when it has one.
    fn array_at(&self, id: u32) -> Option<usize> {
        self.arrays
            .binary_search_by_key(&id, |(node, _)| *node)
            .ok()
            .map(|i| self.arrays[i].1 as usize)
    }
    /// The concept array as it was read: each node put back with its nested concepts where
    /// they were among its members.
    pub(crate) fn concepts(&self) -> Vec<Value> {
        // (built from the last node back: a node's children are made before it)
        let mut made: Vec<Option<Value>> = Vec::with_capacity(self.len());
        made.resize_with(self.len(), || None);
        for id in (0..self.len() as u32).rev() {
            let mut node = self.node(id);
            if let Some(at) = self.array_at(id) {
                let children: Vec<Value> = self
                    .children(id)
                    .map(|c| made[c as usize].take().expect("made before its parent"))
                    .collect();
                if let Some(members) = node.as_object_mut() {
                    members.shift_insert(at.min(members.len()), "concept".into(), children.into());
                }
            }
            made[id as usize] = Some(node);
        }
        self.roots()
            .map(|id| made[id as usize].take().expect("made"))
            .collect()
    }
    /// The fact `make` makes of node `id` for ordinal `ord`, kept while it is among the most
    /// recently made (`FACT_CACHE_BYTES`).
    pub(crate) fn fact(&self, ord: usize, make: impl FnOnce() -> Value) -> Arc<Value> {
        let key = ord as u32;
        if let Some((fact, _)) = self.lock().kept.get(&key) {
            return fact.clone();
        }
        let fact = Arc::new(make());
        let bytes = value_bytes(&fact) + std::mem::size_of::<Value>() + 64;
        let mut kept = self.lock();
        if kept.kept.insert(key, (fact.clone(), bytes)).is_none() {
            kept.queue.push_back(key);
            kept.bytes += bytes;
        }
        while kept.bytes > FACT_CACHE_BYTES
            && kept.queue.len() > 1
            && let Some(old) = kept.queue.pop_front()
        {
            if let Some((_, b)) = kept.kept.remove(&old) {
                kept.bytes -= b;
            }
        }
        fact
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, FactCache> {
        self.facts.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The bytes held: the texts, the tables and the facts kept.
    pub(crate) fn held_bytes(&self) -> usize {
        let kept = self.lock();
        self.text.capacity()
            + 4 * (self.starts.capacity() + self.next.capacity())
            + 8 * self.arrays.capacity()
            + kept.bytes
            + kept.kept.capacity() * 40
            + kept.queue.capacity() * 4
    }
}

/// An estimate of the heap bytes `v` holds (not counting `v` itself), as serde_json lays
/// out a value with `preserve_order`: an object's entries (hash, key, value) and its hash
/// table, an array's items, and every string's bytes, each allocation rounded as an allocator
/// rounds small ones.
pub(crate) fn value_bytes(v: &Value) -> usize {
    let mut total = 0;
    let mut pending = vec![v];
    let value = std::mem::size_of::<Value>();
    let entry = value + std::mem::size_of::<String>() + 8;
    while let Some(v) = pending.pop() {
        match v {
            Value::String(s) => total += allocation(s.capacity()),
            Value::Array(items) => {
                total += allocation(items.capacity() * value);
                pending.extend(items);
            }
            Value::Object(members) => {
                let n = members.len();
                if n > 0 {
                    // (the entries, and the table of their positions: buckets a power of two
                    // at least 8/7 of the entries, a word and a control byte each)
                    let buckets = (n * 8).div_ceil(7).next_power_of_two().max(4);
                    total += allocation(n * entry) + allocation(buckets * 9 + 16);
                }
                for (key, item) in members {
                    total += allocation(key.len());
                    pending.push(item);
                }
            }
            _ => {}
        }
    }
    total
}

/// The bytes an allocation of `n` bytes takes (glibc: 8 bytes of header, 16-byte steps, at
/// least 32); none for none.
pub(crate) fn allocation(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (n + 8).div_ceil(16).max(2) * 16
    }
}

/// Whether a resource's nodes are worth packing: a CodeSystem with concepts.
pub(crate) fn packable(resource: &Value) -> bool {
    get(resource, "resourceType").and_then(Value::as_str) == Some("CodeSystem")
        && get(resource, "concept")
            .and_then(Value::as_array)
            .is_some_and(|c| !c.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn concepts_come_back_as_read() {
        let concepts = json!([
            {"code":"a","concept":[{"code":"b","x":[1,2.5,{"y":null}]},{"display":"no code","concept":[{"code":"c"}]}],"display":"A"},
            "not an object",
            {"concept":"not an array","code":"d"},
            {"code":"e","concept":[]},
            {"code":"f\"\u{e9}","designation":[{"language":"fr","value":"\u{e9}t\u{e9}"}]}
        ]);
        let (packed, walked) = Packed::new(concepts.as_array().unwrap(), 3).unwrap();
        assert_eq!(Value::Array(packed.concepts()), concepts);
        assert_eq!(packed.len(), 8);
        assert_eq!(packed.depth, 3);
        assert_eq!(packed.roots().collect::<Vec<_>>(), [0, 4, 5, 6, 7]);
        assert_eq!(packed.children(0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(packed.children(2).collect::<Vec<_>>(), [3]);
        // (a node without a code is passed over with what is nested in it)
        assert_eq!(walked, [0, 1, 5, 6, 7]);
        assert_eq!(packed.node(0), json!({"code":"a","display":"A"}));
        assert_eq!(packed.text(5), r#"{"concept":"not an array","code":"d"}"#);
    }
}
