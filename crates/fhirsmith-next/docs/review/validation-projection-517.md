# Successful ValueSet validation and supplement scope

Follow-up to the [rejected-filter measurements](validation-probes-517.md). The [local run](../../../.agent-scratch/fhirsmith-next/runs/validation-projection-517/) uses the same SNOMED test edition, HTTP client and official suite pin. Baseline and candidate are release builds of the working tree immediately before and after the four server files changed.

## What the server can reuse

The original check knew whether an imported value set accepted a code. To choose a display, it walked the includes again and checked their filters, lists and imports. Even when a lookup hit the raw fact cache, the server could reapply supplements.

The [membership traversal](../../src/engine/compose/membership.rs) now records the index of the first matching include in the existing per-traversal memo. Each entry is still scoped by compiled node and version. An intersection must pass every import before its result can be used. A later use of the same child can reuse that child's winner even if an earlier intersection failed.

[Display selection](../../src/engine/validate/inspect.rs) follows these recorded matches. A clause's listed annotation takes precedence, then its first matching import. Stored expansions still use their own annotation index. A code entered as an alias keeps its separate canonical lookup. The membership check borrows the initial fact only for the same system, version, code and supplement scope. A rebound version or an import that adds a supplement retains the separate lookup. Supplement comparison is valid inside a single validation tree because imports inherit the parent view and can add only supplements.

[Status reporting](../../src/engine/validate/request.rs) still checks each visited reference's metadata. It skips evaluating the last import's membership again when there is no subsequent import or clause depending on its result.

There is no new process, thread or edition cache. The membership result uses more space than a boolean per visited import. The borrowed evidence and results live only for one traversal.

## Measurement

Use [validation_probes.py](../../tools/measure/validation_probes.py) with two local servers and SNOMED test edition 20250909. The three supplement cases use the same inline code and Dutch designation. The direct case binds the language pack on the request. The inherited case adds a child that gets that same pack from the request. The local case binds it only in the child. The last-include case uses seven filters that reject the code followed by a whole-system include.

The baseline executable matched the previous run's final SHA-256. Each pass starts fresh servers. A second pass swaps the ports and launch order. Each paired block alternates which server goes first. Times in microseconds are medians of block means. Changes are medians of within-pair percentages. CPU measures scheduler runtime across server threads. The counts show how many paired blocks favored the new server.

With normal CPU scheduling, each case used 32 paired blocks of 125 requests per server.

| Case | HTTP before | HTTP after | HTTP change | Faster / 32 | CPU before | CPU after | CPU change | Lower / 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| whole | 282.3 | 293.6 | +0.7% | 13 | 185.5 | 189.5 | -2.7% | 17 |
| included | 320.8 | 351.0 | +5.2% | 12 | 213.9 | 227.8 | +5.3% | 13 |
| outside | 362.9 | 346.5 | -0.7% | 18 | 244.5 | 232.9 | +0.2% | 16 |
| excluded | 362.2 | 348.6 | -3.1% | 22 | 244.9 | 235.5 | -4.4% | 19 |
| included-last | 574.6 | 567.0 | -2.7% | 19 | 436.7 | 421.6 | -3.8% | 18 |
| outside-eight | 579.9 | 533.9 | -6.1% | 17 | 426.3 | 395.9 | -7.1% | 20 |
| supplement-direct | 278.8 | 264.5 | -5.5% | 20 | 179.7 | 162.0 | -6.6% | 22 |
| supplement-inherited | 362.1 | 298.6 | -18.5% | 27 | 240.9 | 188.5 | -19.7% | 31 |
| supplement-local | 325.9 | 301.3 | -6.8% | 23 | 218.1 | 194.7 | -12.0% | 27 |

The follow-up pinned both servers to Linux CPU 4 and the client to CPU 2 with `taskset`. Requests stayed serial. This controls CPU placement and also changes the available parallelism. Each case used 48 paired blocks of 125 requests per server.

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| whole | 258.5 | 253.1 | +0.0% | 24 | 144.0 | 140.9 | -2.1% | 34 |
| included | 275.8 | 273.0 | -0.7% | 24 | 158.1 | 157.0 | -1.6% | 30 |
| outside | 314.9 | 325.7 | +1.0% | 20 | 177.5 | 177.1 | +0.0% | 24 |
| excluded | 330.4 | 336.0 | +0.3% | 23 | 187.0 | 188.4 | -1.1% | 34 |
| included-last | 467.1 | 432.0 | -7.2% | 45 | 318.2 | 284.3 | -11.5% | 46 |
| outside-eight | 447.5 | 445.3 | -0.2% | 25 | 301.1 | 301.0 | -0.3% | 26 |
| supplement-direct | 264.0 | 265.0 | -2.4% | 28 | 131.0 | 125.6 | -3.9% | 45 |
| supplement-inherited | 277.7 | 242.5 | -12.2% | 46 | 167.3 | 132.8 | -20.8% | 48 |
| supplement-local | 288.3 | 263.2 | -8.7% | 43 | 167.6 | 145.0 | -13.2% | 48 |

The largest repeatable gains were on inherited and child-local supplements. In the fixed-CPU comparison the new server used less CPU in all 48 paired blocks of both cases. The simple matching filter was 5.2% slower under normal scheduling and 0.7% faster with fixed placement. Its timing remains inconclusive. These single-client measurements on a shared machine do not predict production throughput.

## Verification

* All 180,000 timed responses matched the warmed response byte for byte within their case and run.
* With a one-byte remote answer cache and a controlled Estonian provider, a direct whole-system validation excluding inactive codes went from three lookups to one. Importing that same definition went from nine to one. Both responses were unchanged. The [uncached regression](../../tests/ecosystem/ecosystem_virtual.rs) checks the imported case.
* The mixed Swiss and Estonian official tests passed 12/12 on R4 and R5. Normal caching still produced four Estonian lookups and five filter requests on each release.
* All 952 enabled Rust tests passed across library, core, ecosystem and regression targets. The normal configuration ignored 109 tests. Clippy passed for library, core and ecosystem with warnings denied. New tests cover rebinding across versions with different code inventories, case variants, and display selection after an intersection fails.
* Round-trip fuzzing passed 233/233 on R4 and 246/246 on R5. Recorded replay had no normalized differences in 3,534 R4 and 206 R5 calls.
* All 2,247 ordered test names and outcomes per release matched the previous official run at suite revision `7c7c7fd9`. R4 had 2,214 passes, 25 skips and eight failures. R5 had 2,231 passes, eight skips and eight failures. The existing offline failures concern Estonia, CPT paging and the SNOMED version inventory.
