//! Exclusive, movable SQLite readers. The pool belongs to one immutable catalog generation.
use super::{Edition, Source};
use crate::edition::{EditionError, NativeFilters};
use std::{
    collections::HashMap,
    ops::Deref,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Idle readers kept for each edition unless the server states its own number.
const IDLE_PER_EDITION: usize = 4;

type IdMapCache = crate::cache::ByteBoundedLru<(PathBuf, PathBuf), Arc<Vec<u32>>>;

pub(super) struct Readers {
    /// Idle readers by edition file, most recently returned last.
    pub(super) idle: Mutex<HashMap<PathBuf, Vec<Edition>>>,
    /// How many idle readers one edition keeps. A request holds at most one
    /// reader of an edition, so with this set to the number of requests that
    /// can run at once no reader that will be wanted again is closed.
    pub(super) idle_per_edition: AtomicUsize,
    filters: Arc<NativeFilters>,
    /// The server's parity profile (`Catalog::with_parity`), handed to each reader leased.
    pub(super) parity: Mutex<crate::parity::Parity>,
    /// The manifest's `errors_for_invalid_codes` (see `View::unknown_code`).
    pub(super) errors_for_invalid_codes: std::sync::atomic::AtomicBool,
    /// Per-ECL time limit in milliseconds (`0` = disabled; default 10,000 ms).
    pub(super) ecl_time_limit_ms: std::sync::atomic::AtomicU64,
    pub(super) reuse: Arc<crate::reuse::Reuse>,
    /// ID maps between two editions of one code system (`Edition::id_map`), by the files
    /// they map from and to, LRU-bounded to `ID_MAP_BYTES` in all. The pool belongs to one
    /// catalog generation, so an edition opened again starts afresh.
    id_maps: Mutex<IdMapCache>,
    /// The display texts a display regex scans, by edition and language (`DisplayTexts`).
    display_texts: Arc<crate::edition::DisplayTexts>,
}

/// The bound of the kept ID maps: 64 MiB (a SNOMED CT edition's map is about 2 MiB).
const ID_MAP_BYTES: usize = 64 << 20;

pub(super) struct ReaderLease {
    pool: Arc<Readers>,
    path: PathBuf,
    reader: Option<Edition>,
}

impl Default for Readers {
    fn default() -> Self {
        Self {
            idle: Mutex::default(),
            idle_per_edition: AtomicUsize::new(IDLE_PER_EDITION),
            filters: Arc::default(),
            parity: Mutex::default(),
            errors_for_invalid_codes: Default::default(),
            ecl_time_limit_ms: std::sync::atomic::AtomicU64::new(10_000),
            reuse: Arc::default(),
            id_maps: Mutex::new(crate::cache::ByteBoundedLru::new(usize::MAX, ID_MAP_BYTES)),
            display_texts: Arc::default(),
        }
    }
}

impl Readers {
    /// The kept ID map from edition file `from` to `to`, else `build`'s, kept.
    pub(super) fn id_map(
        &self,
        from: &std::path::Path,
        to: &std::path::Path,
        build: impl FnOnce() -> Result<Option<Vec<u32>>, EditionError>,
    ) -> Result<Option<Arc<Vec<u32>>>, EditionError> {
        let key = (from.to_owned(), to.to_owned());
        {
            let mut maps = self.id_maps.lock().unwrap();
            if let Some(map) = maps.get(&key) {
                return Ok(Some(map.clone()));
            }
        }
        let Some(map) = build()? else {
            return Ok(None);
        };
        let map = Arc::new(map);
        let bytes = map.len() * std::mem::size_of::<u32>();
        let mut maps = self.id_maps.lock().unwrap();
        if !maps.contains_key(&key) {
            let _ = maps.insert(key, map.clone(), bytes);
        }
        Ok(Some(map))
    }
    /// Whether a reader of the edition was opened in this pool (idle now, or not).
    pub(super) fn has_idle_or_used(&self, path: &std::path::Path) -> bool {
        self.idle.lock().unwrap().contains_key(path)
    }
    pub(super) fn take(self: &Arc<Self>, source: &Source) -> Result<ReaderLease, EditionError> {
        let available = self
            .idle
            .lock()
            .unwrap()
            .get_mut(&source.path)
            .and_then(Vec::pop);
        let mut reader = match available {
            Some(reader) => reader,
            None => {
                crate::trace::annotate("opened", || true.into());
                let mut reader = crate::timing::measure(|t| &mut t.open, || source.open_reader())?;
                reader.shared = source.shared.clone();
                reader.share_native_filters(&self.filters, &source.path);
                reader.reuse = self.reuse.clone();
                reader.display_texts = Some((self.display_texts.clone(), source.path.clone()));
                reader
            }
        };
        reader.parity = *self.parity.lock().unwrap();
        Ok(ReaderLease {
            pool: self.clone(),
            path: source.path.clone(),
            reader: Some(reader),
        })
    }
}

impl Deref for ReaderLease {
    type Target = Edition;
    fn deref(&self) -> &Edition {
        self.reader.as_ref().unwrap()
    }
}

impl Drop for ReaderLease {
    fn drop(&mut self) {
        let mut reader = self.reader.take().unwrap();
        if std::thread::panicking() || !reader.release_request() {
            return;
        }
        let limit = self.pool.idle_per_edition.load(Ordering::Relaxed).max(1);
        let evicted = {
            let mut idle = self.pool.idle.lock().unwrap();
            let idle = idle.entry(std::mem::take(&mut self.path)).or_default();
            let evicted = (idle.len() >= limit).then(|| idle.remove(0));
            idle.push(reader);
            evicted
        };
        drop(evicted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use serde_json::json;
    use std::{
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };

    #[test]
    fn overlapping_scopes_are_exclusive_and_reusable_after_cancellation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("one.db");
        let db = crate::edition::test_file::create(
            &path,
            "urn:test:one",
            1,
            1,
            |_| "Z".into(),
            |_| None,
            &[],
        );
        drop(db);
        let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
        let other_release = Arc::new(catalog.bind_resources(vec![]));
        assert!(Arc::ptr_eq(&catalog.readers, &other_release.readers));
        let cancelled = Arc::new(AtomicBool::new(false));
        let old = catalog
            .view(vec![], &json!({}))
            .with_control(Instant::now() + Duration::from_secs(60), cancelled.clone());
        let first = old.edition(&catalog.editions[0]).unwrap();
        cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(first.sql_progress_control_probe().is_err());
        let next = old.clone().with_control(
            Instant::now() + Duration::from_secs(60),
            Arc::new(AtomicBool::new(false)),
        );
        let second = next.edition(&catalog.editions[0]).unwrap();
        assert!(!std::rc::Rc::ptr_eq(&first, &second));
        assert!(second.sql_progress_control_probe().is_ok());
        assert!(first.sql_progress_control_probe().is_err());
        drop(first);
        drop(old);
        assert_eq!(Arc::strong_count(&cancelled), 1);
        let idle = |catalog: &Catalog| {
            let idle = catalog.readers.idle.lock().unwrap();
            idle.values().map(Vec::len).sum::<usize>()
        };
        assert_eq!(idle(&catalog), 1);
        // The only idle connection is the cancelled one. Move it to another worker.
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let view = other_release.view(vec![], &json!({}));
                    assert!(
                        view.edition(&other_release.editions[0])
                            .unwrap()
                            .sql_progress_control_probe()
                            .is_ok()
                    );
                    assert_eq!(idle(&other_release), 0);
                })
                .join()
                .unwrap()
        });
        drop(second);
        drop(next);

        let mut leases: Vec<_> = (0..IDLE_PER_EDITION + 2)
            .map(|_| catalog.readers.take(&catalog.editions[0]).unwrap())
            .collect();
        let last_marker = Arc::default();
        leases.last_mut().unwrap().reader.as_mut().unwrap().shared = Arc::clone(&last_marker);
        for lease in leases {
            drop(lease);
        }
        assert_eq!(idle(&catalog), IDLE_PER_EDITION);
        let lease = catalog.readers.take(&catalog.editions[0]).unwrap();
        assert!(Arc::ptr_eq(&lease.shared, &last_marker));
    }
}
