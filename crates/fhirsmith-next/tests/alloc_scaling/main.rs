#[path = "../common/mod.rs"]
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

pub(crate) fn allocation_count() -> u64 {
    ALLOCATIONS.with(Cell::get)
}

mod scaling_task157;
mod scaling_task163;

#[test]
fn canonical_lookup_allocations() {
    use fhirsmith_next::Catalog;
    use serde_json::json;
    use std::sync::Arc;

    // The same URL can denote different resource types.
    let url = "https://example.org/terminology/shared";
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":url,"version":"1","content":"complete"}),
                json!({"resourceType":"ValueSet","url":url,"version":"2","status":"active"}),
            ],
        )
        .unwrap(),
    );
    let p = json!({"resourceType":"Parameters"});
    let view = catalog.view(vec![], &p);
    for (kind, version) in [("CodeSystem", "1"), ("ValueSet", "2")] {
        assert_eq!(view.resolve(kind, url, None).unwrap()["version"], version);
        // Hits also clone the JSON result. Report that cost separately from misses.
        let before = allocation_count();
        for _ in 0..100 {
            std::hint::black_box(view.resolve(kind, url, None));
        }
        eprintln!(
            "100 {kind} hits: {} allocations",
            allocation_count() - before
        );
    }
    let missing = "https://example.org/terminology/missing";
    assert!(view.resolve("ValueSet", missing, None).is_none());
    let before = allocation_count();
    for _ in 0..100 {
        assert!(view.resolve("ValueSet", missing, None).is_none());
    }
    assert_eq!(
        allocation_count() - before,
        0,
        "canonical misses must not allocate"
    );
}
