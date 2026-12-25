//! Task 157: what an indexed upload holds, counted by a counting allocator (each allocation
//! as glibc lays it out: an 8-byte header, 16-byte steps, at least 32 bytes), not RSS.
use fhirsmith_next::{Catalog, Indexed, json_digest};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
static TRACKING_ACTIVE: AtomicBool = AtomicBool::new(false);
thread_local! {
    static TRACKED_THREAD: Cell<bool> = const { Cell::new(false) };
    static IS_RECLAIM: Cell<bool> = const { Cell::new(false) };
}
fn chunk(n: usize) -> isize {
    (n + 8).div_ceil(16).max(2) as isize * 16
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if TRACKED_THREAD.try_with(Cell::get).unwrap_or(false) {
            LIVE.fetch_add(chunk(l.size()), Ordering::Relaxed);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if TRACKED_THREAD.try_with(Cell::get).unwrap_or(false)
            || (TRACKING_ACTIVE.load(Ordering::Relaxed)
                && IS_RECLAIM.try_with(Cell::get).unwrap_or(false))
        {
            LIVE.fetch_sub(chunk(l.size()), Ordering::Relaxed);
        }
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if TRACKED_THREAD.try_with(Cell::get).unwrap_or(false) {
            LIVE.fetch_add(chunk(n) - chunk(l.size()), Ordering::Relaxed);
        }
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

/// Marks the background `reclaim` thread so deallocations performed there during a tracked
/// `upload_memory` test are subtracted from `LIVE` without counting allocations from
/// unrelated test threads running concurrently in the `ecosystem` test binary.
struct TagReclaim;
impl Drop for TagReclaim {
    fn drop(&mut self) {
        IS_RECLAIM.with(|f| f.set(true));
    }
}

/// Serializes `upload_memory` tests and scopes `LIVE` accounting to the current thread
/// plus background `reclaim` deallocations.
static ONE: Mutex<()> = Mutex::new(());
struct TrackGuard {
    _guard: std::sync::MutexGuard<'static, ()>,
}
impl TrackGuard {
    fn enter() -> Self {
        let _guard = ONE.lock().unwrap();
        fhirsmith_next::free_later(TagReclaim);
        fhirsmith_next::settle_freed();
        LIVE.store(0, Ordering::Relaxed);
        TRACKING_ACTIVE.store(true, Ordering::Relaxed);
        TRACKED_THREAD.with(|f| f.set(true));
        Self { _guard }
    }
}
impl Drop for TrackGuard {
    fn drop(&mut self) {
        fhirsmith_next::settle_freed();
        TRACKED_THREAD.with(|f| f.set(false));
        TRACKING_ACTIVE.store(false, Ordering::Relaxed);
    }
}
fn live() -> isize {
    fhirsmith_next::settle_freed();
    LIVE.load(Ordering::Relaxed)
}

/// A code system of `n` concepts as task 149's uploads are: a code and a display each.
fn flat_cs(n: usize) -> String {
    let concepts: Vec<Value> = (0..n)
        .map(|i| json!({"code":format!("C{i}"),"display":format!("Concept {i} display")}))
        .collect();
    json!({"resourceType":"CodeSystem","url":"http://example.org/cs/flat","version":"1",
        "status":"active","content":"complete","caseSensitive":true,"hierarchyMeaning":"is-a",
        "concept":concepts})
    .to_string()
}
/// A code system of `n` concepts in groups of ten under a parent each, with a property, a
/// designation and an extension each.
fn rich_cs(n: usize) -> String {
    let concept = |i: usize| {
        json!({"code":format!("R{i}"),"display":format!("Rich concept {i}"),
            "designation":[{"language":"de","value":format!("Begriff {i}")}],
            "property":[{"code":"status","valueCode":"active"}],
            "extension":[{"url":"urn:test:x","valueInteger":i}]})
    };
    let groups: Vec<Value> = (0..n / 10)
        .map(|g| {
            let mut parent = concept(g * 10);
            parent["concept"] = (1..10).map(|k| concept(g * 10 + k)).collect();
            parent
        })
        .collect();
    json!({"resourceType":"CodeSystem","url":"http://example.org/cs/rich","version":"1",
        "status":"active","content":"complete","caseSensitive":true,
        "property":[{"code":"status","type":"code"}],"concept":groups})
    .to_string()
}
fn listed_vs(n: usize) -> String {
    let concepts: Vec<Value> = (0..n)
        .map(|i| json!({"code":format!("C{i}"),"display":format!("Concept {i} display")}))
        .collect();
    json!({"resourceType":"ValueSet","url":"http://example.org/vs/listed","status":"active",
        "compose":{"include":[{"system":"http://example.org/cs/flat","concept":concepts}]}})
    .to_string()
}

/// The bytes an upload's index holds, read from its text as a request reads it, and its
/// `held_bytes` estimate.
fn upload(text: &str) -> (usize, usize, Indexed) {
    let before = live();
    let parsed = fhirsmith_next::json_parse::parse(text, &|_| false)
        .unwrap()
        .value;
    let index = Indexed::upload(parsed);
    let held = (live() - before) as usize;
    eprintln!(
        "{} bytes of text: {held} held ({:.2}x), held_bytes {}",
        text.len(),
        held as f64 / text.len() as f64,
        index.held_bytes()
    );
    (held, index.held_bytes(), index)
}

fn assert_estimate(what: &str, measured: usize, estimate: usize) {
    let ratio = estimate as f64 / measured as f64;
    assert!(
        (0.8..=1.25).contains(&ratio),
        "{what}: held_bytes {estimate} for {measured} held"
    );
}

#[test]
fn a_large_code_system_upload_holds_less_than_three_times_its_text() {
    let _one = TrackGuard::enter();
    let text = flat_cs(200_000);
    let (held, estimate, index) = upload(&text);
    // (it held 9.2 times its text as a tree, 13.4 with its tables, before task 157: 2.6 now)
    assert!(
        held < 3 * text.len(),
        "{held} held for {} bytes of text",
        text.len()
    );
    assert_estimate("flat", held, estimate);
    // facts made from the texts are kept up to a bound, and counted
    let before = live();
    for i in 0..200_000 {
        assert!(index.fact(&format!("C{i}")).is_some());
    }
    let facts = (live() - before) as usize;
    eprintln!("facts {facts}, held_bytes {}", index.held_bytes());
    assert!(facts < 12 << 20, "{facts} held by facts");
    assert_estimate("facts", held + facts, index.held_bytes());

    let text = rich_cs(50_000);
    let (held, estimate, _index) = upload(&text);
    assert!(
        held < 3 * text.len(),
        "{held} held for {} bytes of text",
        text.len()
    );
    assert_estimate("rich", held, estimate);
}

#[test]
fn a_large_value_set_upload_holds_about_its_text() {
    let _one = TrackGuard::enter();
    let text = listed_vs(100_000);
    let (held, estimate, _index) = upload(&text);
    // (its compose is kept as text, parsed while requests read it: 8.6 times as a tree)
    assert!(
        held < 3 * text.len() / 2,
        "{held} held for {} bytes of text",
        text.len()
    );
    assert_estimate("value set", held, estimate);
}

/// The upload index store keeps no more than its bound of what the indexes hold.
#[test]
fn the_upload_store_bounds_what_its_indexes_hold() {
    let _one = TrackGuard::enter();
    let bound = 24 << 20;
    let before = live();
    let catalog = Catalog::load(vec![], vec![])
        .unwrap()
        .with_upload_cache_bytes(bound);
    let base = live();
    let uploads: Vec<Value> = (0..8)
        .map(|n| {
            let mut r: Value = serde_json::from_str(&flat_cs(40_000)).unwrap();
            r["url"] = format!("http://example.org/cs/{n}").into();
            r
        })
        .collect();
    let inputs = live();
    for r in &uploads {
        catalog.index(r);
    }
    let (counted, kept) = catalog.upload_index_bytes();
    let held = (live() - inputs) as usize;
    eprintln!("store: {held} held, {counted} counted, {kept} kept");
    assert!(counted <= bound, "{counted} counted");
    assert!(kept >= 2 && kept < uploads.len(), "{kept} kept");
    assert!(
        held <= bound * 11 / 10,
        "{held} held under a bound of {bound}"
    );
    assert!(catalog.cached_index(json_digest(&uploads[7]).0).is_some());
    drop(catalog);
    let _ = (before, base);
}

/// (for the record: what the same texts hold indexed as an installed resource is, as a tree)
#[test]
#[ignore]
fn as_a_tree() {
    let _one = TrackGuard::enter();
    for text in [flat_cs(200_000), rich_cs(50_000), listed_vs(100_000)] {
        let before = live();
        let parsed = fhirsmith_next::json_parse::parse(&text, &|_| false)
            .unwrap()
            .value;
        let tree = live() - before;
        let index = Indexed::new(parsed);
        let held = live() - before;
        let _ = index.search("concept 7");
        let searched = live() - before;
        eprintln!(
            "{} bytes: tree {:.2}x, indexed {:.2}x, with its name index {:.2}x",
            text.len(),
            tree as f64 / text.len() as f64,
            held as f64 / text.len() as f64,
            searched as f64 / text.len() as f64
        );
    }
}
