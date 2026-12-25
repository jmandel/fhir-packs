# Borrowing installed catalog keys

Follow-up to [map and version reuse](map-reuse.md). The [local run](../../../.agent-scratch/fhirsmith-next/runs/catalog-borrow/) compares the new server with the measured 4d1aeab release. The baseline SHA-256 matches the previous run's final binary.

## Change

The installed catalog used to create two temporary strings every time it searched by resource type and URL. Even a missing URL paid this cost. Catalog construction still owns the strings, and the new lookup key borrows both. The existing hashbrown dependency supports comparison across those key types. Both derive the same hash implementation and the index still uses the standard library's randomized hasher. Candidate order within each key is unchanged.

The supplied resource index already borrowed both fields. The OCL check for an installed CodeSystem now uses the borrowed key too. Remote cache keys and the upload index are unchanged. There is no new cache or startup pass.

## How to reproduce

* Run `cargo test --release --locked -p fhirsmith-next --test alloc_scaling -- canonical_lookup_allocations --nocapture` with the same test on both versions. The baseline should fail the zero-allocation assertion. The [test](../../tests/alloc_scaling/main.rs) counts allocations on the calling thread after warmup and uses the same URL for two distinct resource types.
* Use the [paired probe procedure](coding-resolution-517.md#how-to-repeat) for resolution and batch workloads. Also run `--installed --blocks 36 --repeats 65` in both server orders. For this last comparison install the CodeSystem from the flat-32 request's tx-resource in both R5 manifests. The installed probes remove that parameter but keep the inline ValueSet and coding list.
* Each block alternates server order. The runner checks every response byte against the first one. Times are median block averages in microseconds per request. Changes are medians of paired percentages. The tests use serial loopback HTTP and Linux thread CPU accounting. Small changes in these timings can reflect scheduling or binary layout.

## Results

Over 100 warmed lookups of each type, misses fell from 200 allocations to zero. Successful CodeSystem and ValueSet lookups each fell from 1,200 to 1,000. A successful call still copies the fixture's JSON to return an owned result. The test asserts zero on misses and reports hit counts because the cost of returning JSON depends on its contents.

| Case | HTTP before | HTTP after | HTTP change | Faster / 72 | CPU before | CPU after | CPU change | Lower / 72 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| installed-one | 190.7 | 189.1 | -1.1% | 42 | 97.2 | 97.1 | -0.1% | 37 |
| installed-32 | 469.3 | 464.2 | -0.7% | 39 | 290.8 | 285.0 | -1.9% | 57 |

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| flat-one | 252.1 | 254.7 | +2.1% | 19 | 122.3 | 122.9 | +1.9% | 21 |
| flat-32 | 528.7 | 519.7 | -1.1% | 30 | 348.1 | 342.1 | -1.9% | 40 |
| imports-32 | 814.6 | 800.7 | -1.2% | 30 | 623.5 | 611.4 | -1.7% | 38 |
| versions-32 | 806.3 | 787.2 | -2.1% | 35 | 617.0 | 601.7 | -2.3% | 41 |
| stored-one | 532.7 | 531.3 | -0.4% | 26 | 347.2 | 347.1 | -0.6% | 29 |
| stored-32 | 771.2 | 765.0 | -1.0% | 33 | 589.5 | 577.8 | -1.9% | 38 |

| Case | HTTP before | HTTP after | HTTP change | Faster / 32 | CPU before | CPU after | CPU change | Lower / 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| batch-inherited | 1000.3 | 999.3 | +0.1% | 16 | 795.0 | 801.0 | -0.4% | 17 |
| batch-mixed | 952.8 | 943.7 | -0.9% | 19 | 755.9 | 751.5 | -0.8% | 20 |
| batch-all-local | 1088.6 | 1083.1 | -0.5% | 18 | 885.8 | 880.4 | -1.0% | 18 |
| batch-distinct-local | 1632.6 | 1563.6 | -3.4% | 27 | 1406.5 | 1366.9 | -2.9% | 30 |
| batch-same-url | 1202.2 | 1182.1 | -1.9% | 22 | 996.8 | 976.0 | -2.6% | 22 |
| concept-2-2-unique | 307.0 | 308.2 | -0.6% | 17 | 135.2 | 135.3 | -0.6% | 18 |
| concept-32-32-unique | 527.8 | 509.6 | -2.3% | 20 | 345.1 | 334.8 | -2.6% | 25 |
| concept-32-4-unique | 382.3 | 373.7 | -2.1% | 26 | 206.8 | 200.8 | -4.4% | 23 |

The single-code controls were repeated with 48 blocks of 100 requests per server order.

| Case | HTTP before | HTTP after | HTTP change | Faster / 96 | CPU before | CPU after | CPU change | Lower / 96 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| flat-one | 250.0 | 244.3 | +2.4% | 38 | 125.3 | 127.8 | +2.5% | 30 |
| stored-one | 530.4 | 522.6 | -1.1% | 56 | 359.5 | 359.3 | -0.6% | 52 |


To check whether the flat-one slowdown applied more broadly, the default probes ran with 24 blocks of 65 requests in each server order.

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| whole | 263.6 | 268.9 | +1.4% | 18 | 139.2 | 140.2 | +0.6% | 23 |
| included | 287.1 | 281.2 | -0.1% | 25 | 152.5 | 151.4 | -0.2% | 25 |
| outside | 340.6 | 336.3 | -0.1% | 25 | 176.1 | 174.6 | -0.9% | 29 |
| excluded | 332.6 | 326.5 | -1.0% | 29 | 177.4 | 174.4 | -1.2% | 33 |
| included-last | 454.1 | 448.2 | +0.4% | 23 | 276.5 | 275.9 | -0.0% | 25 |
| outside-eight | 479.8 | 482.4 | +1.0% | 22 | 300.1 | 300.4 | +0.9% | 19 |
| supplement-direct | 257.2 | 254.2 | +0.1% | 24 | 123.1 | 122.3 | -1.2% | 30 |
| supplement-inherited | 261.5 | 260.2 | -0.8% | 27 | 132.6 | 131.6 | -0.6% | 26 |
| supplement-local | 274.8 | 274.5 | -0.5% | 25 | 140.6 | 140.3 | -0.2% | 25 |

## Interpretation

The four uploaded 32-code resolution cases used 1.7–2.3% less CPU. The installed 32-code case used 1.9% less CPU in the paired comparison and improved in 57 of 72 blocks. Its HTTP change was small, with only 39 of 72 blocks faster. There is no evidence here of a large latency improvement.

The flat single-code request with an uploaded CodeSystem was slower in both runs. On repeat, the paired CPU increase was 2.5%, roughly 3 microseconds. Both server orders showed the increase. The single-code installed control was essentially flat. The nine SNOMED and supplement controls ranged from a 1.2% decrease to a 0.9% increase in CPU. The results support retaining the allocation savings for repeated lookups. A service dominated by small inline definitions should check its own traffic mix.

## Parity

* The live JS oracle at aad63954 matched all 42 probes per release on R4 and R5. The installed timing cases compare the two Rust builds.
* No normalized replay response changed across 3,534 R4 and 206 R5 calls.
* Rust passed 479 expansion/validation round trips and 10 batch/single consistency checks.
* All 2,247 ordered official outcomes per release matched the baseline at suite revision 7c7c7fd9. R4 passed 2,214 with 25 skips. R5 passed 2,231 with eight skips. Both retained eight failures covering CPT paging, SNOMED version inventory and six offline Estonian ecosystem cases.
* Library, core, ecosystem, regression and allocation tests passed 966 with 114 ignored. These suites used the server package at optimization level zero with debug assertions and release dependencies. The allocation probe also passed in the normal optimized release used for the HTTP benchmarks and gates.
* Formatting and Clippy with warnings denied passed for the checked targets.
