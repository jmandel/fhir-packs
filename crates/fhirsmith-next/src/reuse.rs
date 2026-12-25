//! Switches and counters for every layer that stores a computed answer and
//! returns it when the same request is seen again. Indexes and precomputed
//! facts over immutable editions are not listed here and cannot be turned off.
//!
//! A disabled layer computes each answer with the same code and stores nothing,
//! so responses are identical with a layer on or off; only the cost differs.
use crate::cache::ByteBoundedLru;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

/// Default entry limit for the cross-session full-expansion cache.
pub const DEFAULT_EXPANSION_MAX_ENTRIES: usize = 512;
/// Default serialized byte budget (64 MiB) for the cross-session full-expansion cache.
pub const DEFAULT_EXPANSION_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Default single-entry serialized byte cap (8 MiB) so one giant page cannot flush the cache.
pub const DEFAULT_EXPANSION_MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;

/// Fast zero-allocation estimate of a JSON value's compact serialized byte size.
pub(crate) fn approx_json_bytes(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => {
            if n.is_u64() || n.is_i64() {
                8
            } else {
                12
            }
        }
        Value::String(s) => s.len().saturating_add(2),
        Value::Array(items) => items.iter().fold(2usize, |acc, item| {
            acc.saturating_add(approx_json_bytes(item))
                .saturating_add(1)
        }),
        Value::Object(map) => map.iter().fold(2usize, |acc, (k, v)| {
            acc.saturating_add(k.len())
                .saturating_add(4)
                .saturating_add(approx_json_bytes(v))
        }),
    }
}

pub struct Layer {
    /// the layer's name in `Reuse::NAMES`, for request traces
    name: &'static str,
    enabled: AtomicBool,
    hits: AtomicU64,
    misses: AtomicU64,
    stores: AtomicU64,
    evictions: AtomicU64,
    bypassed: AtomicU64,
}

impl Default for Layer {
    fn default() -> Self {
        Self::named("")
    }
}

impl Layer {
    fn named(name: &'static str) -> Self {
        Self {
            name,
            enabled: AtomicBool::new(true),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            stores: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            bypassed: AtomicU64::new(0),
        }
    }
    /// Reads the switch. A disabled layer counts the request as bypassed. A request traced
    /// with `_trace=cold` sees every layer off (crate::trace).
    pub fn enabled(&self) -> bool {
        let on = self.enabled.load(Relaxed) && !crate::trace::cold();
        if !on {
            self.bypassed.fetch_add(1, Relaxed);
        }
        on
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Relaxed)
    }
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Relaxed);
    }
    pub fn hit(&self) {
        self.hits.fetch_add(1, Relaxed);
        crate::trace::reuse(self.name, true);
    }
    pub fn miss(&self) {
        self.misses.fetch_add(1, Relaxed);
        crate::trace::reuse(self.name, false);
    }
    pub fn store(&self) {
        self.stores.fetch_add(1, Relaxed);
    }
    pub fn evict(&self, entries: usize) {
        self.evictions.fetch_add(entries as u64, Relaxed);
    }
    pub fn hits(&self) -> u64 {
        self.hits.load(Relaxed)
    }
    pub fn misses(&self) -> u64 {
        self.misses.load(Relaxed)
    }
    pub fn stores(&self) -> u64 {
        self.stores.load(Relaxed)
    }
    pub fn evictions(&self) -> u64 {
        self.evictions.load(Relaxed)
    }
    pub fn bypassed(&self) -> u64 {
        self.bypassed.load(Relaxed)
    }
    fn report(&self) -> Value {
        let (hits, misses) = (self.hits(), self.misses());
        json!({
            "enabled": self.is_enabled(),
            "hits": hits,
            "misses": misses,
            "stores": self.stores(),
            "evictions": self.evictions(),
            "bypassed": self.bypassed(),
            "hit_rate": if hits + misses == 0 { Value::Null } else { json!(hits as f64 / (hits + misses) as f64) },
        })
    }
}

/// Cached full `$expand` result plus any client copyright statements recorded while building it.
#[derive(Clone)]
pub(crate) struct CachedExpansion {
    pub value: Arc<Value>,
    pub statements: Vec<&'static str>,
}

/// One instance is shared by the R4 and R5 catalogs and routers of a process.
pub struct Reuse {
    /// Which codes of an installed enumerated ValueSet exist in an edition.
    pub listed_ordinals: Layer,
    /// Concept sets selected by one native filter, shared between readers.
    pub filter_sets: Layer,
    /// Compiled indexes of client-supplied resources recognised when sent again, keyed by
    /// content digest. The index of a resource a session holds is kept with this off
    /// (`Catalog::session_index`): it is the session's state.
    pub upload_index: Layer,
    /// Cross-session full `$expand` responses (both installed-catalog ValueSets and
    /// client-supplied inline `valueSet` / `tx-resource` / session expansions keyed by exact
    /// content digest), bounded by entry count and serialized byte budget (with fresh UUID
    /// `identifier` and `timestamp` stamped on every hit).
    pub expansions: Layer,
    expansion_cache: Mutex<ByteBoundedLru<String, CachedExpansion>>,
}

impl Default for Reuse {
    fn default() -> Self {
        Self {
            listed_ordinals: Layer::named("listed_ordinals"),
            filter_sets: Layer::named("filter_sets"),
            upload_index: Layer::named("upload_index"),
            expansions: Layer::named("expansions"),
            expansion_cache: Mutex::new(
                ByteBoundedLru::new(DEFAULT_EXPANSION_MAX_ENTRIES, DEFAULT_EXPANSION_MAX_BYTES)
                    .with_max_entry_bytes(DEFAULT_EXPANSION_MAX_ENTRY_BYTES),
            ),
        }
    }
}

impl Reuse {
    pub const NAMES: [&'static str; 4] = [
        "listed_ordinals",
        "filter_sets",
        "upload_index",
        "expansions",
    ];

    pub fn layers(&self) -> [(&'static str, &Layer); 4] {
        [
            ("listed_ordinals", &self.listed_ordinals),
            ("filter_sets", &self.filter_sets),
            ("upload_index", &self.upload_index),
            ("expansions", &self.expansions),
        ]
    }

    /// Look up a cached full expansion by canonical key. Respects the `expansions` switch
    /// and `_trace=cold` (counting disabled/cold requests as bypassed).
    pub(crate) fn get_expansion(&self, key: &str) -> Option<CachedExpansion> {
        if !self.expansions.enabled() {
            return None;
        }
        let hit = {
            let mut cache = self
                .expansion_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cache.get(key).cloned()
        };
        if hit.is_some() {
            self.expansions.hit();
        } else {
            self.expansions.miss();
        }
        hit
    }

    /// Store a full expansion in the bounded LRU cache. Oversized entries exceeding the
    /// single-entry cap are skipped without evicting existing entries; evicted entries are
    /// freed off the request thread.
    pub(crate) fn store_expansion(
        &self,
        key: String,
        value: Value,
        approx_bytes: usize,
        statements: Vec<&'static str>,
    ) {
        if !self.expansions.is_enabled() || crate::trace::cold() {
            return;
        }
        let mut evicted = Vec::new();
        let entry = CachedExpansion {
            value: Arc::new(value),
            statements,
        };
        let stored = {
            let mut cache = self
                .expansion_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cache.insert_evicting(key, entry, approx_bytes, &mut evicted)
        };
        if stored {
            self.expansions.store();
        }
        if !evicted.is_empty() {
            self.expansions.evict(evicted.len());
            crate::reclaim::later(evicted);
        }
    }

    /// Current `(approx_bytes, entries)` held in the full-expansion cache.
    pub fn expansion_cache_bytes(&self) -> (usize, usize) {
        let cache = self
            .expansion_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (cache.total_bytes(), cache.len())
    }

    /// Reconfigure the full-expansion cache bounds (clears existing entries).
    pub fn set_expansion_cache_limits(
        &self,
        max_entries: usize,
        max_bytes: usize,
        max_entry_bytes: usize,
    ) {
        let mut cache = self
            .expansion_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *cache = ByteBoundedLru::new(max_entries, max_bytes).with_max_entry_bytes(max_entry_bytes);
    }

    /// Applies `on`, `off`, or a comma-separated list such as
    /// `filter_sets=off,listed_ordinals=on`. Later items override earlier ones.
    pub fn configure(&self, spec: &str) -> Result<(), String> {
        let flag = |value: &str| match value.trim() {
            "on" | "true" | "1" => Ok(true),
            "off" | "false" | "0" => Ok(false),
            other => Err(format!("answer reuse: expected on or off, found '{other}'")),
        };
        for item in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match item.split_once('=') {
                None => {
                    let on = flag(item)?;
                    for (_, layer) in self.layers() {
                        layer.set_enabled(on);
                    }
                }
                Some((name, value)) => {
                    let on = flag(value)?;
                    let name = name.trim();
                    let Some((_, layer)) = self.layers().into_iter().find(|(n, _)| *n == name)
                    else {
                        return Err(format!(
                            "answer reuse: unknown layer '{name}' (layers: {})",
                            Self::NAMES.join(", ")
                        ));
                    };
                    layer.set_enabled(on);
                }
            }
        }
        Ok(())
    }

    pub fn report(&self) -> Value {
        Value::Object(
            self.layers()
                .into_iter()
                .map(|(name, layer)| (name.to_owned(), layer.report()))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_apply_in_order_and_reject_unknown_names() {
        let reuse = Reuse::default();
        assert!(reuse.layers().iter().all(|(_, l)| l.is_enabled()));
        reuse.configure("off,filter_sets=on").unwrap();
        for (name, layer) in reuse.layers() {
            assert_eq!(layer.is_enabled(), name == "filter_sets", "{name}");
        }
        reuse.configure(" listed_ordinals = on ").unwrap();
        assert!(reuse.listed_ordinals.is_enabled());
        assert!(reuse.configure("listed=off").is_err());
        assert!(reuse.configure("listed_ordinals=maybe").is_err());
        // (layers that were removed are unknown names)
        assert!(reuse.configure("listed_text=on").is_err());
        assert!(reuse.configure("ranked_text=off").is_err());
        assert_eq!(reuse.layers().map(|(n, _)| n), Reuse::NAMES);
    }

    #[test]
    fn report_counts_and_hit_rate() {
        let reuse = Reuse::default();
        reuse.listed_ordinals.hit();
        reuse.listed_ordinals.hit();
        reuse.listed_ordinals.hit();
        reuse.listed_ordinals.miss();
        reuse.listed_ordinals.store();
        reuse.listed_ordinals.evict(2);
        reuse.filter_sets.set_enabled(false);
        assert!(!reuse.filter_sets.enabled());
        let report = reuse.report();
        assert_eq!(report["listed_ordinals"]["hit_rate"], 0.75);
        assert_eq!(report["listed_ordinals"]["evictions"], 2);
        assert_eq!(report["filter_sets"]["bypassed"], 1);
        assert_eq!(report["filter_sets"]["hit_rate"], Value::Null);
    }

    #[test]
    fn expansion_cache_enforces_entry_and_byte_bounds_and_switches() {
        let reuse = Reuse::default();
        // 1. Entry count + LRU promotion + eviction
        reuse.set_expansion_cache_limits(2, 10_000, 5_000);
        assert!(reuse.get_expansion("k1").is_none());
        assert_eq!(reuse.expansions.misses(), 1);
        reuse.store_expansion("k1".into(), json!({"id": 1}), 100, vec![]);
        reuse.store_expansion("k2".into(), json!({"id": 2}), 100, vec![]);
        assert_eq!(reuse.expansion_cache_bytes(), (200, 2));
        // Touch k1 so k2 becomes LRU
        assert_eq!(reuse.get_expansion("k1").unwrap().value["id"], 1);
        assert_eq!(reuse.expansions.hits(), 1);
        // Insert k3 -> evicts k2, keeps k1
        reuse.store_expansion("k3".into(), json!({"id": 3}), 100, vec![]);
        assert_eq!(reuse.expansions.evictions(), 1);
        assert!(reuse.get_expansion("k2").is_none());
        assert!(reuse.get_expansion("k1").is_some());
        assert!(reuse.get_expansion("k3").is_some());

        // 2. Byte cap + oversized single entry skipped without evicting existing entries
        reuse.set_expansion_cache_limits(10, 250, 200);
        reuse.store_expansion("a".into(), json!({"v": "a"}), 120, vec![]);
        reuse.store_expansion("b".into(), json!({"v": "b"}), 120, vec![]);
        assert_eq!(reuse.expansion_cache_bytes(), (240, 2));
        // Oversized entry (> max_entry_bytes = 200) must be skipped, leaving a & b intact
        reuse.store_expansion("huge".into(), json!({"v": "huge"}), 201, vec![]);
        assert_eq!(reuse.expansion_cache_bytes(), (240, 2));
        assert!(reuse.get_expansion("huge").is_none());
        assert!(reuse.get_expansion("a").is_some());
        // Adding c (120 bytes) exceeds max_bytes (250) -> evicts LRU (b)
        reuse.store_expansion("c".into(), json!({"v": "c"}), 120, vec![]);
        assert_eq!(reuse.expansion_cache_bytes(), (240, 2));
        assert!(reuse.get_expansion("b").is_none());
        assert!(reuse.get_expansion("a").is_some());
        assert!(reuse.get_expansion("c").is_some());

        // 3. `expansions=off` bypasses reads and stores nothing
        reuse.configure("expansions=off").unwrap();
        let stores_before = reuse.expansions.stores();
        assert!(reuse.get_expansion("a").is_none());
        assert_eq!(reuse.expansions.bypassed(), 1);
        reuse.store_expansion("d".into(), json!({"v": "d"}), 50, vec![]);
        assert_eq!(reuse.expansions.stores(), stores_before);
        reuse.configure("expansions=on").unwrap();
        assert!(reuse.get_expansion("d").is_none());

        // 4. `_trace=cold` bypasses reads and stores nothing even while layer is enabled
        let _trace_scope = crate::trace::scope();
        crate::trace::begin(
            crate::trace::Mode::Cold,
            crate::clock::Instant::now(),
            "GET",
            "/test",
            "/test",
        );
        let bypassed_before = reuse.expansions.bypassed();
        let stores_before = reuse.expansions.stores();
        assert!(reuse.get_expansion("a").is_none());
        assert_eq!(reuse.expansions.bypassed(), bypassed_before + 1);
        reuse.store_expansion("cold_key".into(), json!({"v": "cold"}), 50, vec![]);
        assert_eq!(reuse.expansions.stores(), stores_before);
        let _ = crate::trace::finish(json!({}));
        drop(_trace_scope);
        assert!(reuse.get_expansion("cold_key").is_none());
    }
}
