//! Zero-dependency O(1) slab-backed LRU caches and cancel-safe async [`SingleFlight`].
//!
//! Shared by `ecosystem`, `ocl`, and `http/uploads` to eliminate O(N) `VecDeque` scans and
//! O(log N) `BTreeMap` tick maps while keeping bounded entry and byte budgets.

use crate::clock::Instant;
#[cfg(not(target_arch = "wasm32"))]
use crate::outbound::lock_unpoison;
use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::watch;

struct Node<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// O(1) slab-backed exact-LRU cache with zero key cloning on cache hits.
pub struct LruCache<K, V> {
    max_entries: usize,
    map: HashMap<K, usize>,
    nodes: Vec<Option<Node<K, V>>>,
    free: Vec<usize>,
    head: Option<usize>, // Most recently used
    tail: Option<usize>, // Least recently used
}

impl<K: Clone + Eq + Hash, V> LruCache<K, V> {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            map: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Look up `key` in O(1), promoting it to MRU without cloning the key.
    pub fn get<Q: ?Sized + Eq + Hash>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let &idx = self.map.get(key)?;
        self.move_to_front(idx);
        Some(&self.nodes[idx].as_ref()?.value)
    }

    /// Look up `key` mutably in O(1), promoting it to MRU without cloning the key.
    pub fn get_mut<Q: ?Sized + Eq + Hash>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let &idx = self.map.get(key)?;
        self.move_to_front(idx);
        Some(&mut self.nodes[idx].as_mut()?.value)
    }

    /// Look up `key` in O(1) without modifying recency order.
    pub fn peek<Q: ?Sized + Eq + Hash>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let &idx = self.map.get(key)?;
        Some(&self.nodes[idx].as_ref()?.value)
    }

    pub fn contains_key<Q: ?Sized + Eq + Hash>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.map.contains_key(key)
    }

    /// Insert or update `key`, promoting it to MRU and evicting the LRU entry if needed.
    /// Returns the previous value if `key` was already present.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(&idx) = self.map.get(&key) {
            let old = std::mem::replace(&mut self.nodes[idx].as_mut().unwrap().value, value);
            self.move_to_front(idx);
            return Some(old);
        }
        while self.map.len() >= self.max_entries {
            if self.pop_lru().is_none() {
                break;
            }
        }
        let idx = self.alloc_node(key.clone(), value);
        self.push_front(idx);
        self.map.insert(key, idx);
        None
    }

    /// Remove `key` in O(1), returning its value if present.
    pub fn remove<Q: ?Sized + Eq + Hash>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let idx = self.map.remove(key)?;
        Some(self.remove_idx(idx).1)
    }

    /// Evict and return the least-recently-used `(key, value)` pair in O(1).
    pub fn pop_lru(&mut self) -> Option<(K, V)> {
        let tail = self.tail?;
        let (key, val) = self.remove_idx(tail);
        self.map.remove(&key);
        Some((key, val))
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.nodes.iter().flatten().map(|n| (&n.key, &n.value))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.nodes
            .iter_mut()
            .flatten()
            .map(|n| (&n.key, &mut n.value))
    }

    /// Retain only entries for which `keep(key, value)` returns `true`.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let mut cur = self.head;
        while let Some(idx) = cur {
            let (next, drop_it) = {
                let node = self.nodes[idx].as_ref().expect("valid slab node");
                (node.next, !keep(&node.key, &node.value))
            };
            if drop_it {
                let (key, _) = self.remove_idx(idx);
                self.map.remove(&key);
            }
            cur = next;
        }
    }

    fn alloc_node(&mut self, key: K, value: V) -> usize {
        let node = Node {
            key,
            value,
            prev: None,
            next: None,
        };
        if let Some(idx) = self.free.pop() {
            self.nodes[idx] = Some(node);
            idx
        } else {
            let idx = self.nodes.len();
            self.nodes.push(Some(node));
            idx
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = {
            let node = self.nodes[idx].as_mut().expect("valid slab node");
            (node.prev.take(), node.next.take())
        };
        match prev {
            Some(p) => self.nodes[p].as_mut().expect("valid prev node").next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].as_mut().expect("valid next node").prev = prev,
            None => self.tail = prev,
        }
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        {
            let node = self.nodes[idx].as_mut().expect("valid slab node");
            node.prev = None;
            node.next = old_head;
        }
        match old_head {
            Some(h) => self.nodes[h].as_mut().expect("valid head node").prev = Some(idx),
            None => self.tail = Some(idx),
        }
        self.head = Some(idx);
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.unlink(idx);
        self.push_front(idx);
    }

    fn remove_idx(&mut self, idx: usize) -> (K, V) {
        self.unlink(idx);
        let node = self.nodes[idx].take().expect("valid slab node");
        self.free.push(idx);
        (node.key, node.value)
    }
}

struct SizedEntry<V> {
    value: V,
    approx_bytes: usize,
}

/// Entry-count and byte-budget (or unit-budget) bounded O(1) exact-LRU cache without TTL.
///
/// Oversized entries exceeding `min(max_entry_bytes, max_bytes)` are skipped without evicting
/// existing cache contents.
pub struct ByteBoundedLru<K, V> {
    lru: LruCache<K, SizedEntry<V>>,
    max_bytes: usize,
    max_entry_bytes: usize,
    total_bytes: usize,
}

impl<K: Clone + Eq + Hash, V> ByteBoundedLru<K, V> {
    /// Create a non-TTL LRU cache bounded by both `max_entries` and `max_bytes`.
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            lru: LruCache::new(max_entries),
            max_bytes,
            max_entry_bytes: max_bytes,
            total_bytes: 0,
        }
    }

    /// Cap the largest single entry eligible for caching (oversized entries are skipped
    /// without evicting existing cache contents).
    pub fn with_max_entry_bytes(mut self, max_entry_bytes: usize) -> Self {
        self.max_entry_bytes = max_entry_bytes;
        self
    }

    /// Look up `key` in O(1), promoting it to MRU without cloning the key.
    pub fn get<Q: ?Sized + Eq + Hash>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.lru.get(key).map(|e| &e.value)
    }

    /// Look up `key` in O(1) without modifying recency order.
    pub fn peek<Q: ?Sized + Eq + Hash>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.lru.peek(key).map(|e| &e.value)
    }

    pub fn contains_key<Q: ?Sized + Eq + Hash>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.lru.contains_key(key)
    }

    /// Look up `key`, promote it to MRU, recompute its byte cost via `recount`, and return a
    /// reference to its value.
    pub fn touch_and_recount<Q: ?Sized + Eq + Hash>(
        &mut self,
        key: &Q,
        recount: impl FnOnce(&V) -> usize,
    ) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let entry = self.lru.get_mut(key)?;
        let new_bytes = recount(&entry.value);
        self.total_bytes = self
            .total_bytes
            .saturating_sub(entry.approx_bytes)
            .saturating_add(new_bytes);
        entry.approx_bytes = new_bytes;
        Some(&entry.value)
    }

    /// Recompute the byte cost of every stored entry (for caches whose values grow lazily).
    pub fn recount_all(&mut self, mut recount: impl FnMut(&K, &V) -> usize) {
        let mut total = 0usize;
        for (k, entry) in self.lru.iter_mut() {
            entry.approx_bytes = recount(k, &entry.value);
            total = total.saturating_add(entry.approx_bytes);
        }
        self.total_bytes = total;
    }

    /// Insert `key` with estimated cost `approx_bytes`, evicting LRU victims until within
    /// entry and byte budgets. Returns `false` (leaving existing entries untouched) if
    /// `approx_bytes` exceeds `min(max_entry_bytes, max_bytes)`.
    pub fn insert(&mut self, key: K, value: V, approx_bytes: usize) -> bool {
        let mut discarded = Vec::new();
        self.insert_evicting(key, value, approx_bytes, &mut discarded)
    }

    /// Like `insert`, collecting evicted `(K, V)` pairs into `evicted` so callers can drop
    /// or count them outside a mutex guard.
    pub fn insert_evicting(
        &mut self,
        key: K,
        value: V,
        approx_bytes: usize,
        evicted: &mut Vec<(K, V)>,
    ) -> bool {
        let single_cap = self.max_entry_bytes.min(self.max_bytes);
        if approx_bytes > single_cap {
            return false;
        }
        if let Some(prev) = self.lru.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.approx_bytes);
        }
        while self.lru.len() >= self.lru.max_entries()
            || self.total_bytes.saturating_add(approx_bytes) > self.max_bytes
        {
            let Some((k, victim)) = self.lru.pop_lru() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(victim.approx_bytes);
            evicted.push((k, victim.value));
        }
        self.total_bytes = self.total_bytes.saturating_add(approx_bytes);
        self.lru.insert(
            key,
            SizedEntry {
                value,
                approx_bytes,
            },
        );
        true
    }

    /// Evict LRU entries until `total_bytes <= limit`, pushing evicted values into `evicted`.
    pub fn fit_evicting(&mut self, limit: usize, evicted: &mut Vec<V>) {
        while self.total_bytes > limit {
            let Some((_, victim)) = self.lru.pop_lru() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(victim.approx_bytes);
            evicted.push(victim.value);
        }
    }

    /// Remove `key` in O(1), updating `total_bytes` and returning its value if present.
    pub fn remove<Q: ?Sized + Eq + Hash>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let removed = self.lru.remove(key)?;
        self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
        Some(removed.value)
    }

    /// Evict and return the least-recently-used `(key, value)` pair in O(1).
    pub fn pop_lru(&mut self) -> Option<(K, V)> {
        let (key, removed) = self.lru.pop_lru()?;
        self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
        Some((key, removed.value))
    }

    /// Retain only entries for which `keep(key, value)` returns `true`, updating `total_bytes`.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let mut total = 0usize;
        self.lru.retain(|k, entry| {
            let ok = keep(k, &entry.value);
            if ok {
                total = total.saturating_add(entry.approx_bytes);
            }
            ok
        });
        self.total_bytes = total;
    }

    pub fn len(&self) -> usize {
        self.lru.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lru.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn clear(&mut self) {
        self.lru.clear();
        self.total_bytes = 0;
    }
}

struct TtlEntry<V> {
    value: V,
    expires_at: Instant,
    approx_bytes: usize,
}

/// Entry-count, byte-budget, and TTL bounded O(1) LRU cache.
pub struct ByteBoundedTtlLru<K, V> {
    lru: LruCache<K, TtlEntry<V>>,
    max_bytes: usize,
    max_entry_bytes: usize,
    total_bytes: usize,
}

impl<K: Clone + Eq + Hash, V> ByteBoundedTtlLru<K, V> {
    /// Create a TTL LRU cache bounded by both `max_entries` and `max_bytes`.
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        let max_bytes = max_bytes.max(1);
        Self {
            lru: LruCache::new(max_entries),
            max_bytes,
            max_entry_bytes: max_bytes,
            total_bytes: 0,
        }
    }

    /// Create an entry-bounded TTL LRU cache without a byte budget cap.
    pub fn entry_bounded(max_entries: usize) -> Self {
        Self {
            lru: LruCache::new(max_entries),
            max_bytes: usize::MAX,
            max_entry_bytes: usize::MAX,
            total_bytes: 0,
        }
    }

    /// Cap the largest single entry eligible for caching (oversized entries are skipped without
    /// evicting existing cache contents).
    pub fn with_max_entry_bytes(mut self, max_entry_bytes: usize) -> Self {
        self.max_entry_bytes = max_entry_bytes.max(1);
        self
    }

    /// Look up `key` in O(1), evicting it if expired and promoting it to MRU on hit.
    pub fn get<Q: ?Sized + Eq + Hash>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let now = Instant::now();
        let expired = self.lru.peek(key).is_some_and(|e| now >= e.expires_at);
        if expired {
            if let Some(removed) = self.lru.remove(key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            }
            return None;
        }
        self.lru.get(key).map(|e| &e.value)
    }

    /// Insert `key` with TTL `ttl` and estimated memory cost `approx_bytes`.
    ///
    /// Returns `false` if the entry exceeds the single-entry byte cap and was skipped.
    pub fn insert(&mut self, key: K, value: V, ttl: Duration, approx_bytes: usize) -> bool {
        let single_cap = self.max_entry_bytes.min(self.max_bytes);
        if approx_bytes > single_cap {
            return false;
        }
        if let Some(prev) = self.lru.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.approx_bytes);
        }
        while self.lru.len() >= self.lru.max_entries()
            || self.total_bytes.saturating_add(approx_bytes) > self.max_bytes
        {
            let Some((_, evicted)) = self.lru.pop_lru() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.approx_bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(approx_bytes);
        self.lru.insert(
            key,
            TtlEntry {
                value,
                expires_at: Instant::now() + ttl,
                approx_bytes,
            },
        );
        true
    }

    pub fn len(&self) -> usize {
        self.lru.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lru.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn clear(&mut self) {
        self.lru.clear();
        self.total_bytes = 0;
    }

    /// Iterate all non-expired `(key, value)` pairs without mutating LRU order.
    pub fn iter_live(&self, now: Instant) -> impl Iterator<Item = (&K, &V)> {
        self.lru
            .iter()
            .filter(move |(_, entry)| now < entry.expires_at)
            .map(|(k, entry)| (k, &entry.value))
    }
}

/// Cancel-safe async single-flight coalescer: concurrent callers for the same key share one
/// remote request; if the leader is aborted or panics, its `Drop` guard frees the slot and
/// wakes followers so a surviving caller immediately takes over.
#[cfg(not(target_arch = "wasm32"))]
pub struct SingleFlight<K, V> {
    in_flight: Mutex<HashMap<K, Arc<watch::Sender<Option<V>>>>>,
}

#[cfg(not(target_arch = "wasm32"))]
struct InflightGuard<'a, K: Eq + Hash, V> {
    map: &'a Mutex<HashMap<K, Arc<watch::Sender<Option<V>>>>>,
    key: Option<K>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<K: Eq + Hash, V> Drop for InflightGuard<'_, K, V> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            lock_unpoison(self.map).remove(&key);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<K: Clone + Eq + Hash, V: Clone> Default for SingleFlight<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<K: Clone + Eq + Hash, V: Clone> SingleFlight<K, V> {
    pub fn new() -> Self {
        Self {
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        lock_unpoison(&self.in_flight).is_empty()
    }

    pub async fn run<C, F, Fut>(&self, key: K, mut check_cache: C, mut load: F) -> V
    where
        C: FnMut() -> Option<V>,
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = V>,
    {
        loop {
            if let Some(hit) = check_cache() {
                return hit;
            }
            let role = {
                let mut guard = lock_unpoison(&self.in_flight);
                if let Some(hit) = check_cache() {
                    return hit;
                }
                if let Some(tx) = guard.get(&key) {
                    Err(tx.subscribe())
                } else {
                    let (tx, _rx) = watch::channel(None);
                    let tx = Arc::new(tx);
                    guard.insert(key.clone(), Arc::clone(&tx));
                    Ok(tx)
                }
            };
            match role {
                Ok(tx) => {
                    let mut inflight_guard = InflightGuard {
                        map: &self.in_flight,
                        key: Some(key.clone()),
                    };
                    let val = load().await;
                    if let Some(k) = inflight_guard.key.take() {
                        lock_unpoison(&self.in_flight).remove(&k);
                    }
                    let _ = tx.send(Some(val.clone()));
                    return val;
                }
                Err(mut rx) => loop {
                    if let Some(val) = rx.borrow().clone() {
                        return val;
                    }
                    if rx.changed().await.is_err() {
                        break;
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn slab_lru_evicts_exact_oldest_and_reuses_freed_slots() {
        let mut cache = LruCache::new(3);
        assert!(cache.is_empty());
        cache.insert("a".to_owned(), 1);
        cache.insert("b".to_owned(), 2);
        cache.insert("c".to_owned(), 3);
        // Touch "a" via &str borrow (zero String clone on hit) -> order: a, c, b
        assert_eq!(cache.get("a"), Some(&1));
        // Updating existing key promotes it -> order: b, a, c
        assert_eq!(cache.insert("b".to_owned(), 20), Some(2));
        // Inserting "d" evicts "c" (LRU)
        cache.insert("d".to_owned(), 4);
        assert_eq!(cache.peek("c"), None);
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("b"), Some(&20));
        assert_eq!(cache.get("d"), Some(&4));
        // Remove middle, head, tail and verify slab reuse never grows unboundedly
        assert_eq!(cache.remove("b"), Some(20));
        assert_eq!(cache.remove("d"), Some(4));
        assert_eq!(cache.remove("a"), Some(1));
        assert!(cache.is_empty());
        for i in 0..50 {
            cache.insert(format!("k{i}"), i);
        }
        assert_eq!(cache.len(), 3);
        assert!(
            cache.nodes.len() <= 4,
            "freed slab slots should be reused, got {} slots",
            cache.nodes.len()
        );
    }

    #[test]
    fn byte_bounded_ttl_lru_enforces_byte_budget_single_cap_and_expiry() {
        let mut cache = ByteBoundedTtlLru::new(10, 1000).with_max_entry_bytes(500);
        // Oversized entry (> 500) is skipped without evicting existing entries.
        assert!(cache.insert("a".to_owned(), 1, Duration::from_secs(60), 400));
        assert!(cache.insert("b".to_owned(), 2, Duration::from_secs(60), 400));
        assert_eq!(cache.total_bytes(), 800);
        assert!(!cache.insert("huge".to_owned(), 99, Duration::from_secs(60), 600));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 800);

        // Touch "a" so "b" is LRU; inserting "c" (400B) exceeds 1000B budget -> evicts "b".
        assert_eq!(cache.get("a"), Some(&1));
        assert!(cache.insert("c".to_owned(), 3, Duration::from_secs(60), 400));
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("c"), Some(&3));
        assert_eq!(cache.total_bytes(), 800);

        // Updating "a" from 400B to 200B adjusts total_bytes accurately.
        assert!(cache.insert("a".to_owned(), 10, Duration::from_secs(60), 200));
        assert_eq!(cache.total_bytes(), 600);

        // Expired entry is evicted on get and frees its bytes.
        assert!(cache.insert("exp".to_owned(), 7, Duration::ZERO, 200));
        assert_eq!(cache.total_bytes(), 800);
        assert_eq!(cache.get("exp"), None);
        assert_eq!(cache.total_bytes(), 600);
    }

    #[test]
    fn byte_bounded_lru_eviction_oversize_recount_and_retain() {
        let mut cache = ByteBoundedLru::new(3, 1000).with_max_entry_bytes(600);
        assert!(cache.insert("a".to_owned(), 1u32, 400));
        assert!(cache.insert("b".to_owned(), 2u32, 400));
        assert_eq!(cache.total_bytes(), 800);

        // Oversized entry (> single cap 600) is skipped WITHOUT evicting "a" or "b".
        let mut evicted = Vec::new();
        assert!(!cache.insert_evicting("huge".to_owned(), 99, 700, &mut evicted));
        assert!(evicted.is_empty());
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 800);
        assert_eq!(cache.peek("a"), Some(&1));
        assert_eq!(cache.peek("b"), Some(&2));

        // Promote "a" so "b" is LRU, then insert "c" (400B) -> evicts "b".
        assert_eq!(cache.get("a"), Some(&1));
        assert!(cache.insert_evicting("c".to_owned(), 3, 400, &mut evicted));
        assert_eq!(evicted, vec![("b".to_owned(), 2)]);
        assert_eq!(cache.total_bytes(), 800);

        // touch_and_recount updates cost in place and promotes to MRU.
        assert_eq!(cache.touch_and_recount("a", |_| 500), Some(&1));
        assert_eq!(cache.total_bytes(), 900);

        // fit_evicting trims LRU ("c") down to 500B.
        let mut trimmed = Vec::new();
        cache.fit_evicting(500, &mut trimmed);
        assert_eq!(trimmed, vec![3]);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.total_bytes(), 500);

        // retain drops matching entries and keeps total_bytes accurate.
        assert!(cache.insert("d".to_owned(), 4, 200));
        assert_eq!(cache.total_bytes(), 700);
        cache.retain(|k, _| k != "a");
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.total_bytes(), 200);
        assert_eq!(cache.peek("d"), Some(&4));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn single_flight_coalesces_concurrent_callers_and_recovers_on_leader_abort() {
        let sf = Arc::new(SingleFlight::<String, usize>::new());
        let started = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));

        let sf1 = Arc::clone(&sf);
        let started1 = Arc::clone(&started);
        let calls1 = Arc::clone(&calls);
        let leader = tokio::spawn(async move {
            sf1.run(
                "k".to_owned(),
                || None,
                || {
                    let s = Arc::clone(&started1);
                    let c = Arc::clone(&calls1);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        s.notify_one();
                        std::future::pending::<usize>().await
                    }
                },
            )
            .await
        });
        started.notified().await;

        let mut followers = Vec::new();
        for _ in 0..4 {
            let sf_f = Arc::clone(&sf);
            let calls_f = Arc::clone(&calls);
            followers.push(tokio::spawn(async move {
                sf_f.run(
                    "k".to_owned(),
                    || None,
                    || {
                        let c = Arc::clone(&calls_f);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            42
                        }
                    },
                )
                .await
            }));
        }

        tokio::time::sleep(Duration::from_millis(20)).await;
        leader.abort();

        for f in followers {
            let val = tokio::time::timeout(Duration::from_secs(2), f)
                .await
                .expect("follower must not deadlock after leader abort")
                .unwrap();
            assert_eq!(val, 42);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(sf.is_empty());
    }
}
