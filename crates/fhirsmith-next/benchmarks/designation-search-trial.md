# Designation-level FTS5 trial

**Decision on the positional prototype.** Keep provider-specific whole-edition search. The later concept-level implementation fixed the listed RxNorm defect and unified supplement search. [Subsequent implementation and measurements](shared-concept-names.md) The replacement improved some multi-system and VSAC queries. Selective SNOMED queries with a common word became substantially slower, and the replacement added source migration and runtime machinery. The implementation and its tests are committed on the local branch `architecture/designation-search`. The scoped-writer and positional tests exercise the representation. Public filter syntax and ranking stayed within the existing API for the comparison.

For broad filters, the experiment favors building candidates at the granularity the operation returns, with one entry per concept. A concept can then be verified or ranked against its individual names after the structural intersection. A small explicit list already provides candidate IDs and can go directly to those names. This is the next design direction for consolidation. The trial measured the individual operations and preserved two-hop selection. A cross-provider implementation of that direction remains untested.

## Production change and remaining defect

Local main takes the reusable part of the experiment from `f29df71`. Eligible single-include explicit lists now page through their source positions whether installed, supplied inline or resolved from a private session. A 10-row page can select its rows before constructing full expansion members. The compiler already knows which definition was selected. Passing that identity removes a second canonical lookup and a full-JSON equality check. Catalog-owned definitions can reuse the bounded index. Private definitions use request-local state. The existing 1,024–60,000-member range and native SNOMED, LOINC and RxNorm provider coverage apply to this operator.

| 12,000-code inline RxNorm list | Previous Rust p95, two runs | Landed change p95 |
|---|---:|---:|
| `extended rele` | 74.4–76.5 ms | 72.9 ms |
| `th` | 68.7–74.1 ms | 62.6 ms |
| `ibupro` | 66.2–67.1 ms | 60.4 ms |

These are 12 serial requests per term per run with answer reuse disabled. All 108 stress responses (30, 3,000 and 12,000 codes), 1,024 sampled benchmark responses and 3,948 Publisher responses matched previous Rust. A pinned test alternates private and installed lists with identical canonical and version but different order and annotations, checking totals, codes and missing-code diagnostics with caches on and off. [Release replay](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/results-fix-ordinal-only.json) · [List timings](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/rxlist-ordinal-only.log)

**Production error at the time of this trial, subsequently fixed in local main.** On the explicit RxNorm list `104884, 207263` with `filter=th`, both FHIRsmith engines return both codes, and only `104884` with `activeOnly=true`. Local main misses the active code. The table above measures performance on the incumbent answers. Version `65fcccf` on `fix/listed-rx-membership` fixes this by matching the preferred display and all applicable names of each listed code. It returned the reference total, ordered codes, displays and inactive flags on all ten targeted requests. Two alternating 50-client trials of the published EX04 sample measured 723–736 ms p95 with the repair and 621–623 ms on the previous engine. This separate test started each server with EX04 first. The repair stays on its branch. A smaller postings-only patch also missed a concept whose preferred display was absent from its atom names. A future index for explicit membership must cover that source field as well as the aliases and archived codes. [Ten adjudicated requests](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/rx-ordinal-answers/scores.json) · [Postings counterexample](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/rx-active-stopword/postings-proof/REPORT.md) · [Targeted repair timing](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/load-fix-clean1.log)

## HTTP latency at 50 clients

Each cell used 64 distinct inputs sampled from the named pool, two seconds of warm-up and eight seconds under load. This is a focused comparison of the same requests. The published TermBox target uses the upstream pool, its original weighting, different hardware and a 30-second window. Local TermBox used the same sampled wires for the non-VSAC rows. Rust used current API ValueSets, jemalloc, six server CPUs, ordering off and all six answer caches off. Values are HTTP p95 in milliseconds. Lower is faster.

| Pool | Query | Rust main, two trials | Positional FTS5 | Repaired FTS5 | Local TermBox | Published TermBox target |
|---|---|---:|---:|---:|---:|---:|
| published | EX03 SNOMED text | 100.3–107.5 | 148.4 | 150.7 | 645.2 | 436.6 |
| published | EX04 VSAC expansion | 1,126.4–1,335.8 | 524.1 | 478.4 | — | 422.7 |
| published | EX07 Multi-system text | 118.3–121.0 | 120.4 | 110.7 | 235.5 | 114.0 |
| published | EX08 SNOMED hierarchy, property and text | 34.8–37.1 | 236.3 | 216.5 | 148.4 | 57.5 |
| nonrepeating | EX03 SNOMED text | 24.8–28.5 | 32.5 | — | 120.7 | — |
| nonrepeating | EX04 VSAC expansion | 118.1–128.2 | 263.3 | 255.3 | — | — |
| nonrepeating | EX07 Multi-system text | 140.5–269.7 | 123.2 | — | 153.9 | — |
| nonrepeating | EX08 SNOMED hierarchy, property and text | 41.5–95.1 | 491.8 | 503.9 | 114.8 | — |

Live TermBox VSAC timings were omitted because its configured catalog differs. The historical EX04 target remains visible for orientation. During load, the driver checked HTTP 200 and the presence of an expansion. A separate replay compared the entire ordered JSON on the same inputs. TermBox can return different expansions for the same request. [Earlier per-case cross-engine adjudications](selection-answers.md) · [Wire inputs and timing ledgers](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation)

## Where to combine text and structural filters

On November 19 we compared two places to execute the same three predicates. Each sampled EX08 request supplied a SNOMED `is-a` root, an attribute and target, and free text. Both arms read the **same concept-level** FTS5 prefix/stem index on SNOMED International 20260701. The Rust arm decoded the edition's two portable Roaring membership sets, intersected their IDs and merged the result with the ordered FTS cursor. The SQL arm joined indexed hierarchy and attribute membership rows, driving from the smaller input, and combined the result with the FTS cursor using SQL `INTERSECT`. A third SQL query materialized both intermediate results before joining them.

| EX08 input pool | Inputs | Rust bitmap intersection p95 | SQLite INTERSECT p95 | SQLite materializing both inputs p95 |
|---|---:|---:|---:|---:|
| Published sample | 64 | **7.87 ms** | 8.35 ms | 20.69 ms |
| Nonrepeating sample | 64 | 13.56 ms | **11.18 ms** | 57.15 ms |

These are single-client candidate selection times. Each cell is the nearest-rank p95 of the per-input median over three warm passes, with equal weight per input and rotating arm order. All three arms returned the same complete ordered candidate IDs on every input on every pass. The experiment starts after lexical normalization and structural key resolution and ends before name verification, activity, provider ranking, totals, or paging. The 57.5 ms published TermBox EX08 target measures the complete HTTP request. Only the earlier HTTP table supports that comparison.

The SQL relation was prepared from 142 independent hierarchy or property facts used by the sample. It stored 1,110,990 memberships in 11.8 MiB, including the hierarchy roots. It took 0.66 s to construct on this machine. This gives SQL a compact, warm relation and leaves the size and cost of indexing a whole edition open. It stores individual terminology facts and computes the requested combinations afresh. The Rust measurement includes reading and decoding the stored bitmaps each time. [Inputs, executable source and raw trials](../../.agent-scratch/fhirsmith-next/runs/search-join-placement)

The concept-ID boundary accommodates either executor. The measured differences leave placement open. Decide using full requests with correct ranked pages and the amount of production search code that can be removed. [Remaining experiment](../AGENDA.md#one-search-index)

## Where the cost came from

- **Small selections.** On a current 50-code LOINC ValueSet filtered by `in`, the first FTS implementation issued a prefix search for each selected designation. End-to-end latency on that wire was 13,456 ms. Directly reading the selected names reduced it to 24 ms with the same 50 results. Main took 39 ms. These three times describe that individual request.
- **Whole editions.** A single warm SNOMED `in` search visited 305,016 matching designation rows to obtain 93,460 concept IDs. Counting FTS row IDs took 47 ms before fetching details or ranking. This extra work also affected a hierarchy or relationship query when the rank of a result depended on the edition-wide search.
- **Private inputs.** A fresh 3,000-concept CodeSystem took 11.7 ms p95 on main and 23.2 ms with per-request database construction. Streaming private names through the matching rules cut the trial to 13.0 ms. For a fresh 3,000-name stored expansion the corresponding values were 13.4, 26.3 and 10.4 ms. Each cell used 24 new HTTP requests and checked the returned bodies.
- **Complexity.** The trial removed generic in-memory postings, the supplement-specific FTS reader and native text scans. It added a shared writer and reader, native artifact migration and publication, private name evaluation, scope-specific reads and retention of imported vocabulary for ranking compatibility. At measured commit `a943e30`, the affected `src` files had 891 more lines before their trailing unit-test modules, excluding `src/engine/tests.rs`. Native indexes for International SNOMED, LOINC 2.82 and RxNorm together occupied 454 MiB. Building them concurrently took 15.6, 11.9 and 4.8 seconds respectively.

## Coverage and response parity

The independent replay sampled 768 distinct published requests across all 20 families and 256 generated requests across four search families. The same 1,024 wires were also replayed after the RxNorm repair. In both replays, each pair had identical status and JSON after removing the top-level expansion identifier and timestamp. Array order, designations, quantities and totals were preserved. The table gives eight-client p95 on first exposure in a running process. EX03 includes the first native index verification on the trial. The 50-client table above measures warmed service.

| Published family | Wires | Rust main p95 | Positional FTS5 p95 | Different responses |
|---|---:|---:|---:|---:|
| CM01 | 32 | 7.3 | 8.1 | 0 |
| CM02 | 32 | 2.7 | 2.7 | 0 |
| EX01 | 32 | 16.5 | 16.9 | 0 |
| EX02 | 32 | 6.9 | 6.3 | 0 |
| EX03 | 64 | 12.3 | 559.3 | 0 |
| EX04 | 64 | 194.8 | 297.4 | 0 |
| EX05 | 32 | 11.3 | 12.9 | 0 |
| EX06 | 32 | 10.1 | 11.2 | 0 |
| EX07 | 64 | 30.4 | 28.1 | 0 |
| EX08 | 64 | 9.4 | 65.3 | 0 |
| FS01 | 32 | 3.0 | 2.7 | 0 |
| LK01 | 32 | 7.1 | 7.0 | 0 |
| LK02 | 32 | 8.8 | 21.4 | 0 |
| LK03 | 32 | 1.7 | 2.6 | 0 |
| LK04 | 32 | 5.2 | 5.3 | 0 |
| LK05 | 32 | 8.2 | 5.6 | 0 |
| SS01 | 32 | 2.2 | 1.9 | 0 |
| VC01 | 32 | 6.5 | 6.8 | 0 |
| VC02 | 32 | 5.7 | 4.7 | 0 |
| VC03 | 32 | 6.7 | 6.9 | 0 |

**IG Publisher.** All 3,948 recorded calls produced the same statuses and normalized bodies on the two Rust builds. Of these, 3,864 returned HTTP 200 and 84 returned a 4xx on both. The traces contain 271 expansions and no operation-level text filter.

| Publisher cohort | Calls | Rust main p95 | Positional FTS5 p95 |
|---|---:|---:|---:|
| development-r4 | 3,534 | 14.58 | 14.82 |
| development-r5 | 206 | 5.02 | 5.14 |
| evaluation-r4 | 71 | 12.63 | 13.43 |
| evaluation-r5 | 137 | 8.66 | 7.22 |

**EHR, agent and backend.** At eight concurrent sessions, both builds completed 48 of 51 ordinary cases on all three repetitions. Neither completed the three exploratory searches. Across 75 paired final EHR edits, p95 was 237.9 ms on main and 251.7 ms on the trial, including time from the edit to the response. The 129 paired agent expansions measured 77.3 and 75.5 ms HTTP p95. These profiles have no measured common traffic weight. [Matched timings](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/workflows-matched.json)

**RxNorm adjudication.** Independent of the benchmark sample, a prefix that matches only a stop word in the designation of an explicitly listed concept exposed a real omission. With an active and an inactive code in the list, both FHIRsmith engines found both for the prefix, and the active code alone with activeOnly. Previous production Rust missed the active code, and FTS5 initially missed both. The prototype repair in `9e64447` matches the complete ordered rows and totals of both reference engines on all ten targeted requests. The two FTS columns above show the measured trees before and after this repair. [Four-code fixture](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/rx-stopword/adjudication.json) · [Active and inactive fixture](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/rx-active-stopword/adjudication.json)

**Graph and language checks.** A two-hop SNOMED constraint with a text filter returned concept `386725007`. A second constraint returned exactly 112 matching concepts with consistent rows across page boundaries, including zero-count and past-end requests. The local 24,650-name Uzbek supplement test passed against its recorded pages for installed and privately supplied names.

**Inputs and reproduction.** Rust used 85 current NLM definitions fetched through the standalone adapter on November 19, 2026, including all ten published EX04 sets. The Round 0 manifest had five native editions. The 27-edition Publisher replay used the same current package on R4 and R5, replacing its previously pinned VSAC resource files. This subset supports the sampled workloads and changes catalog-search volumes relative to historical results. The source archive includes the manifests, exact wires, binaries, SHA-256 identities, measurement driver and per-request results. [NLM receipt](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/receipt.json) · [Driver](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/run.py) · [All sampled results](../../.agent-scratch/fhirsmith-next/runs/designation-search-implementation/results-qual.json)

### Supplement designations and client scope

We repeated a real R4 `ValueSet/$expand` over LOINC 2.83 with `filter=glyukoza`, `displayLanguage=uz` and `count=10`. Both the build landed on main and the earlier positional FTS5 prototype returned the ten recorded codes and Uzbek displays in the recorded order. The same page appeared with a server-configured global supplement, a one-request `tx-resource` upload activated with `useSupplement`, the initial upload in a mutable client session, and a later request in that session that requested the supplement without uploading it again. The first code was `100746-7`.

An ordinary subsequent request and a second session each returned zero rows for the same word. Explicitly requesting the private supplement by canonical from either context returned HTTP 422 with a missing-supplement issue. The comparison checked page content and visibility. Upload latency and repeated-search p95 on the proposed shared concept index still need measurement. [Probe and per-case results](../../.agent-scratch/fhirsmith-next/runs/supplement-search-scope)
