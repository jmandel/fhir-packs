//! Per-edition shared caches and bounded per-request filter membership caches.
use super::{Edition, Id, Result, Set, ecl, maps};
use std::collections::HashMap;

/// A set of concepts as a bitmap of local IDs (`Edition::listed_ids`, the listed concepts;
/// `Edition::search_candidates`).
pub(crate) struct LiveIds(pub(super) Vec<u64>);
impl LiveIds {
    pub(super) fn of(set: Set) -> Self {
        Self(set.into_absolute_words())
    }
    pub(super) fn contains(&self, id: Id) -> bool {
        self.0
            .get(id as usize / 64)
            .is_some_and(|word| word & (1u64 << (id % 64)) != 0)
    }
}

/// An empty slot can be retried after cancellation during initialization.
#[derive(Default)]
pub(crate) struct FoldedNameCache {
    pub(super) names: std::sync::Mutex<Option<FoldedNameSource>>,
}
#[derive(Clone)]
pub(super) enum FoldedNameSource {
    Sparse(std::sync::Arc<[(i64, String)]>),
    Scan,
}

/// What is derived from one edition's file on first use and shared by all its pooled readers
/// (`Edition::shared`, one `Arc` per catalog source). Each is built lazily where it is read.
#[derive(Default)]
pub(crate) struct EditionShared {
    pub(super) link_points: std::sync::Mutex<HashMap<(i64, String, Id), bool>>,
    /// LOINC: the names a text search reads, by language
    pub(crate) language_names: LanguageNamesOf,
    /// RxNorm: the name postings of its text search
    pub(crate) rxnorm_names: std::sync::OnceLock<crate::concept_names::NamePostings<Id>>,
    pub(crate) map_targets: maps::MapTargets,
    pub(crate) folded_names: FoldedNameCache,
    /// The stored `rank` order (id -> place)
    pub(crate) rank: std::sync::OnceLock<Vec<Id>>,
    /// Number of aliases (that are not also a concept code) per concept id (`counts[id]`),
    /// read when a selection lists aliases (`alias_listing`).
    pub(crate) alias_counts: std::sync::OnceLock<Box<[u32]>>,
    /// Every concept the walk of the whole edition from its roots reaches, in walk order
    /// (`usual_whole_ids`): built by the first walk that reads every concept's children,
    /// then kept (4 bytes a concept).
    pub(crate) whole_walk: std::sync::OnceLock<Vec<Id>>,
    /// Compact CSR graph of active refinable concept links for ECL refinements, built
    /// lazily on first non-trivial refinement.
    pub(crate) link_csr: ecl::LinkCsrCell,
    /// SNOMED CT: the language a text filter searches when the request names none it has
    pub(crate) search_default: std::sync::OnceLock<String>,
    /// The concepts of each status reading (`Edition::reading_set`)
    pub(crate) readings: std::sync::Mutex<HashMap<String, std::sync::Arc<Set>>>,
    /// SNOMED CT modules with alternate identifiers in a known scheme (identifier maps)
    pub(crate) identifier_modules: std::sync::OnceLock<Vec<(String, Vec<String>)>>,
    /// The listed concepts (`listed_ids`), read on first use and shared by all pooled readers
    pub(crate) live: std::sync::OnceLock<std::sync::Arc<LiveIds>>,
    /// The concepts a whole-system text search can find (`search_candidates`), shared by all readers
    pub(crate) searchable: std::sync::OnceLock<std::sync::Arc<LiveIds>>,
}
impl EditionShared {
    /// Empty; a LOINC edition's (`loinc` names its file) makes its search names when asked.
    pub(crate) fn new(loinc: Option<std::path::PathBuf>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            language_names: LanguageNamesOf::for_file(loinc),
            ..Default::default()
        })
    }
}

/// A LOINC edition's names that a text search reads, by the search's language
/// (`Edition::search_names_in`), kept once made: made on a thread of their own (English after
/// start, another language when a search first asks for it); a search before then reads the
/// names of its candidates by SQL as before.
type LanguageNameMap = HashMap<String, std::sync::Arc<std::sync::OnceLock<Vec<u64>>>>;

#[derive(Default)]
pub(crate) struct LanguageNamesOf {
    /// the edition file (none: never made)
    pub(crate) path: Option<std::path::PathBuf>,
    pub(super) lists: std::sync::Arc<std::sync::Mutex<LanguageNameMap>>,
    pub(super) active_builds: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
pub(super) const MAX_LANGUAGE_NAME_CACHE: usize = 64;
pub(super) const MAX_CONCURRENT_LANGUAGE_BUILDS: usize = 4;

fn valid_language_subtag(lang: &str) -> bool {
    !lang.is_empty() && lang.len() <= 8 && lang.bytes().all(|b| b.is_ascii_alphabetic())
}

pub(super) struct BuildSlotGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl Drop for BuildSlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Release);
    }
}

/// Removes an empty `OnceLock` entry from `LanguageNamesOf::lists` if a build fails or
/// panics before populating it, preventing permanently leaked language slots.
struct RemoveOnFailure {
    lists: std::sync::Arc<std::sync::Mutex<LanguageNameMap>>,
    lang: String,
    list: std::sync::Arc<std::sync::OnceLock<Vec<u64>>>,
}
impl Drop for RemoveOnFailure {
    fn drop(&mut self) {
        if self.list.get().is_none() {
            let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
            if lists
                .get(&self.lang)
                .is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &self.list))
            {
                lists.remove(&self.lang);
            }
        }
    }
}

pub(super) fn try_acquire_build_slot(
    active: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> Option<BuildSlotGuard> {
    let mut cur = active.load(std::sync::atomic::Ordering::Acquire);
    loop {
        if cur >= MAX_CONCURRENT_LANGUAGE_BUILDS {
            return None;
        }
        match active.compare_exchange_weak(
            cur,
            cur + 1,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        ) {
            Ok(_) => return Some(BuildSlotGuard(active.clone())),
            Err(next) => cur = next,
        }
    }
}

impl LanguageNamesOf {
    pub(crate) fn for_file(path: Option<std::path::PathBuf>) -> Self {
        Self {
            path,
            lists: Default::default(),
            active_builds: Default::default(),
        }
    }
    /// The names in `lang` when made; else None, and they are made on a thread unless
    /// that is under way. Rejects invalid language tags, caps total cached languages, and
    /// limits concurrent background builds so untrusted language headers cannot trigger
    /// thread storms or unbounded memory growth.
    pub(crate) fn ready_or_make(
        &self,
        lang: &str,
    ) -> Option<std::sync::Arc<std::sync::OnceLock<Vec<u64>>>> {
        if cfg!(target_arch = "wasm32") || !valid_language_subtag(lang) {
            return None;
        }
        let path = self.path.clone()?;
        let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = lists.get(lang) {
            return list.get().is_some().then(|| list.clone());
        }
        if lists.len() >= MAX_LANGUAGE_NAME_CACHE {
            return None;
        }
        let slot_guard = try_acquire_build_slot(&self.active_builds)?;
        let list: std::sync::Arc<std::sync::OnceLock<Vec<u64>>> = Default::default();
        lists.insert(lang.to_owned(), list.clone());
        drop(lists);
        let lang_owned = lang.to_owned();
        let lists_arc = self.lists.clone();
        let list_for_thread = list.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("lang-names-{lang_owned}"))
            .spawn(move || {
                let _guard = slot_guard;
                let _cleanup = RemoveOnFailure {
                    lists: lists_arc,
                    lang: lang_owned.clone(),
                    list: list_for_thread.clone(),
                };
                crate::catalog::lowest_priority();
                match Edition::open_sqlite(&path).and_then(|e| e.search_names_in(&lang_owned)) {
                    Ok(names) => {
                        let _ = list_for_thread.set(names);
                    }
                    Err(e) => eprintln!("{}: names in {lang_owned}: {e}", path.display()),
                }
            });
        if let Err(e) = spawned {
            eprintln!("failed to spawn language name build thread for {lang}: {e}");
            let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
            if lists
                .get(lang)
                .is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &list))
            {
                lists.remove(lang);
            }
        }
        None
    }
    /// The names in `lang`, made now on this thread unless they are made or being made
    /// (the warm-up); whether they were made here.
    pub(crate) fn make(&self, lang: &str) -> Result<bool> {
        if cfg!(target_arch = "wasm32") || !valid_language_subtag(lang) {
            return Ok(false);
        }
        let Some(path) = &self.path else {
            return Ok(false);
        };
        let list: std::sync::Arc<std::sync::OnceLock<Vec<u64>>> = Default::default();
        {
            let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
            if lists.contains_key(lang) || lists.len() >= MAX_LANGUAGE_NAME_CACHE {
                return Ok(false);
            }
            lists.insert(lang.to_owned(), list.clone());
        }
        let _cleanup = RemoveOnFailure {
            lists: self.lists.clone(),
            lang: lang.to_owned(),
            list: list.clone(),
        };
        let names = Edition::open_sqlite(path)?.search_names_in(lang)?;
        let _ = list.set(names);
        Ok(true)
    }
}

pub(super) const PROBE_BITS_MAX_ENTRIES: usize = 256;
/// 16 MiB word budget (2,097,152 × 8 bytes = 16 MiB).
pub(super) const PROBE_BITS_MAX_WORDS: usize = 2_097_152;

/// Bounded per-request LRU cache of membership bitmaps for broad filters.
pub(super) struct ProbeBitsCache {
    lru: crate::cache::ByteBoundedLru<String, std::sync::Arc<Vec<u64>>>,
}

impl Default for ProbeBitsCache {
    fn default() -> Self {
        Self {
            lru: crate::cache::ByteBoundedLru::new(PROBE_BITS_MAX_ENTRIES, PROBE_BITS_MAX_WORDS),
        }
    }
}

impl ProbeBitsCache {
    pub(super) fn clear(&mut self) {
        self.lru.clear();
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.lru.len()
    }

    #[cfg(test)]
    pub(super) fn total_words(&self) -> usize {
        self.lru.total_bytes()
    }

    pub(super) fn peek(&self, key: &str) -> Option<&std::sync::Arc<Vec<u64>>> {
        self.lru.peek(key)
    }

    pub(super) fn get(&mut self, key: &str) -> Option<std::sync::Arc<Vec<u64>>> {
        self.lru.get(key).cloned()
    }

    pub(super) fn insert(&mut self, key: String, bits: std::sync::Arc<Vec<u64>>) {
        let words = bits.len();
        let _ = self.lru.insert(key, bits, words);
    }
}
