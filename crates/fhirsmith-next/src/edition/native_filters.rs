//! Only successful native predicates are shared. All overlays are evaluated outside Edition.
use super::Set;
use crate::cache::ByteBoundedLru;
use crate::reuse::Layer;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

type Key = [u8; 32];
/// Default byte budget for shared native filter results (64 MiB).
/// Dense bitmaps for 4M-concept editions are ~500 KiB each, so 500k–4M concept editions
/// cache smoothly while pathological oversized sets are rejected without OOM.
pub(crate) const DEFAULT_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Fixed per-entry metadata overhead (HashMap slot + slab node + Key + Arc).
const ENTRY_OVERHEAD: usize = 128;

pub(crate) struct NativeFilters {
    max_bytes: usize,
    inner: Mutex<ByteBoundedLru<Key, Arc<Set>>>,
}

impl Default for NativeFilters {
    fn default() -> Self {
        Self::with_budget(DEFAULT_MAX_BYTES)
    }
}

fn entry_bytes(set: &Set) -> usize {
    ENTRY_OVERHEAD.saturating_add(set.heap_bytes())
}

pub(super) fn source_key(path: &Path) -> Key {
    Sha256::digest(path.as_os_str().as_encoded_bytes()).into()
}

pub(super) fn key(source: &Key, filter: &str) -> Key {
    Sha256::new()
        .chain_update(source)
        .chain_update(filter)
        .finalize()
        .into()
}

impl NativeFilters {
    pub(crate) fn with_budget(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            inner: Mutex::new(ByteBoundedLru::new(usize::MAX, max_bytes)),
        }
    }

    pub(super) fn get(&self, layer: &Layer, key: &Key) -> Option<Arc<Set>> {
        let mut entries = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let found = entries.get(key).cloned();
        drop(entries);
        if found.is_some() {
            layer.hit();
        } else {
            layer.miss();
        }
        found
    }

    pub(super) fn put(&self, layer: &Layer, key: Key, set: &Arc<Set>) {
        let bytes = entry_bytes(set);
        if bytes > self.max_bytes {
            return;
        }
        let mut retired = Vec::new();
        let mut entries = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if entries.get(&key).is_some() {
            return;
        }
        if entries.insert_evicting(key, set.clone(), bytes, &mut retired) {
            if !retired.is_empty() {
                layer.evict(retired.len());
            }
            layer.store();
        }
        drop(entries);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edition::Edition;

    #[test]
    fn cache_limits_lru_and_source_identity() {
        let empty: Arc<Set> = Arc::default();
        let unit = entry_bytes(&empty);
        // Budget holds exactly 4 empty entries.
        let cache = NativeFilters::with_budget(unit * 4);
        let layer = &Layer::default();
        let a = source_key(Path::new("a"));
        let b = source_key(Path::new("b"));
        for i in 0..4 {
            cache.put(layer, key(&a, &i.to_string()), &empty);
        }
        // Touch "0" so it becomes MRU; "1" becomes LRU.
        assert!(cache.get(layer, &key(&a, "0")).is_some());
        assert!(cache.get(layer, &key(&b, "0")).is_none());
        // Inserting "4" must evict LRU ("1"), NOT "0".
        cache.put(layer, key(&a, "4"), &empty);
        assert!(cache.get(layer, &key(&a, "1")).is_none());
        assert!(cache.get(layer, &key(&a, "0")).is_some());
        assert!(cache.get(layer, &key(&a, "4")).is_some());

        // Entries larger than total budget are cleanly rejected without clearing existing entries.
        let oversized = Arc::new((0..4_000u32).step_by(20).collect::<Set>());
        assert!(entry_bytes(&oversized) > unit * 4);
        cache.put(layer, key(&a, "too-big"), &oversized);
        assert!(cache.get(layer, &key(&a, "too-big")).is_none());
        assert!(cache.get(layer, &key(&a, "0")).is_some());

        // Large dense 4M-ordinal set fits easily inside the default 64 MiB budget.
        let default_cache = NativeFilters::default();
        let four_million = Arc::new((1..=4_000_000u32).collect::<Set>());
        assert!(entry_bytes(&four_million) < DEFAULT_MAX_BYTES);
        default_cache.put(layer, key(&a, "4m"), &four_million);
        assert_eq!(
            default_cache.get(layer, &key(&a, "4m")).unwrap().len(),
            4_000_000
        );
        assert!(layer.evictions() >= 1);
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn repeated_native_filter_on_distinct_connections() {
        let dir = crate::edition::test_fixtures_dir();
        let path = dir.join("sct-intl-20250201-lo.db");
        let pred = serde_json::json!({"property":"concept","op":"is-a","value":"404684003"});
        for _ in 0..3 {
            let cache = Arc::new(NativeFilters::default());
            let mut cold = Edition::open(&path).unwrap();
            let mut warm = Edition::open(&path).unwrap();
            cold.share_native_filters(&cache, &path);
            warm.share_native_filters(&cache, &path);
            let start = crate::clock::Instant::now();
            let built = cold.cached_filter(&pred).unwrap();
            let elapsed = start.elapsed();
            let start = crate::clock::Instant::now();
            let hit = warm.cached_filter(&pred).unwrap();
            eprintln!(
                "{} ordinals, new {:?}, shared {:?}",
                built.len(),
                elapsed,
                start.elapsed()
            );
            assert!(built.len() > 10_000);
            assert!(Arc::ptr_eq(&built, &hit));
        }
    }
}
