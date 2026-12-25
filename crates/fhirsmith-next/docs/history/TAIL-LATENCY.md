# Where the terminology server spends its p95

This study profiles the earlier Rust engine. The integrated implementation has its own [Round 0 scorecard](IMPLEMENTATION-PLAN.md#round-0-scorecard) and [matched IG Publisher timings](IMPLEMENTATION-PLAN.md#publisher-performance).

I would change the contract between the terminology engine and its providers. A bound selection should support testing one code, counting distinct members exactly, and returning a window in the required order. Back them with edition-local concept IDs, indexed membership and a compact store of the facts needed for the page. A previously unseen inline ValueSet can compose these operations on its first request. An installed definition can reuse the same binding across requests.

Under 50 clients, whole-SNOMED validation took 78 ms at p95 against a published TermBox target of about 14 ms. For the multi-system filter `chlor`, returning **zero rows** still took 130 ms with one client. Conversely, paging a 92,446-member SNOMED hierarchy took **0.44 ms** to count and **45 ms** to return 1,000 rows. These are different physical jobs. The Publisher replay also shows the cost of persisting a new inline definition to a mutable session. The same small validation took 6.93 ms on its first mutable call and 0.40 ms on its first sealed call.

![Comparison of published and local benchmark p95 by case, and latency distributions for R4 Publisher operations](../../benchmarks/tail-latency.png)

## Published benchmark traffic

One frozen native Rust release ran all 20 Health Samurai Round 0 cases. Each row is a separate closed-loop workload of 50 clients for 30 seconds. A fast case emits more requests, so pooling these 3,094,747 requests would silently give more weight to the fast operations. Each row below has its own denominator. The rightmost column counts published assertions that failed during the Rust run. Passing the preflight and satisfying every randomized assertion are separate results. [Round 0 breakdown](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/) · [Published numeric results](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/site/src/data/round-0.json)

| Case | Rust calls | Rust p50 / p95 / p99, ms | TermBox p50 / p95 / p99, ms | p95 ratio¹ | Rust / TermBox req/s | Failed checks |
| --- | --- | --- | --- | --- | --- | --- |
| FS01 · FHIR resource search | 71,008 | 18.7 / 31.0 / 39.5 | 10.7 / 26.2 / 43.5 | 1.18× | 2,351 / 3,608 | 0 |
| LK01 · SNOMED lookup | 111,672 | 11.8 / 21.1 / 32.7 | 6.5 / 13.7 / 19.5 | 1.54× | 3,720 / 6,844 | 0 |
| LK02 · LOINC lookup | 87,040 | 15.8 / 23.8 / 34.3 | 6.7 / 14.3 / 20.7 | 1.66× | 2,899 / 6,554 | 0 |
| LK03 · Package lookup | 152,102 | 9.0 / 15.9 / 20.2 | 7.1 / 15.8 / 25.4 | 1.01× | 5,066 / 6,104 | 0 |
| LK04 · RxNorm lookup | 226,131 | 5.6 / 11.8 / 19.8 | 5.9 / 12.1 / 17.5 | 0.98× | 7,535 / 7,566 | 0 |
| LK05 · Missing SNOMED code | 466,520 | 2.5 / 5.9 / 18.1 | 6.6 / 13.5 / 19.4 | 0.44× | 15,547 / 6,760 | 0 |
| VC01 · Whole SNOMED, code | 22,411 | 66.1 / 78.3 / 84.4 | 6.6 / 14.2 / 22.3 | 5.51× | 745 / 6,537 | 0 |
| VC02 · Whole SNOMED, display | 22,200 | 66.8 / 78.8 / 84.8 | 6.7 / 13.5 / 19.5 | 5.84× | 738 / 6,649 | 0 |
| VC03 · SNOMED is-a membership | 167,304 | 8.0 / 14.0 / 24.3 | 7.0 / 13.6 / 19.1 | 1.03× | 5,572 / 6,462 | 0 |
| EX01 · SNOMED hierarchy pages | 5,273 | 264.1 / 449.3 / 748.3 | 165.9 / 274.7 / 328.0 | 1.64× | 174 / 282 | 0 |
| EX02 · SNOMED hierarchy filters | 11,043 | 104.0 / 275.4 / 515.4 | 33.3 / 81.7 / 187.8 | 3.37× | 365 / 1,226 | 43 |
| EX03 · SNOMED text | 8,408 | 170.5 / 239.9 / 400.3 | 149.4 / 436.6 / 820.6 | 0.55× | 277 / 270 | 0 |
| EX04 · VSAC listed codes | 3,473 | 415.0 / 629.4 / 883.2 | 176.5 / 422.7 / 653.1 | 1.49× | 114 / 235 | 32 |
| EX05 · SNOMED intensional | 15,106 | 80.2 / 201.5 / 400.3 | 32.0 / 62.4 / 119.0 | 3.23× | 501 / 1,361 | 100 |
| EX06 · RxNorm intensional | 17,084 | 71.7 / 178.9 / 419.1 | 32.4 / 92.1 / 206.1 | 1.94× | 565 / 1,193 | 0 |
| EX07 · Multi-system text | 3,969 | 364.7 / 529.5 / 674.0 | 58.8 / 114.0 / 150.4 | 4.64× | 131 / 757 | 0 |
| EX08 · SNOMED combined filters | 46,291 | 28.6 / 49.5 / 107.8 | 33.7 / 57.5 / 74.5 | 0.86× | 1,540 / 1,366 | 0 |
| SS01 · SNOMED subsumption | 372,592 | 3.3 / 7.1 / 18.3 | 5.4 / 10.9 / 16.4 | 0.65× | 12,417 / 8,287 | 0 |
| CM01 · SNOMED replacement | 417,318 | 2.8 / 6.6 / 17.4 | 4.9 / 9.8 / 14.9 | 0.68× | 13,908 / 9,117 | 10,895 |
| CM02 · Package translation | 867,802 | 1.2 / 3.4 / 5.1 | 4.9 / 9.7 / 14.5 | 0.36× | 28,922 / 9,183 | 12,026 |

¹ Local Rust divided by published TermBox. Each server reported zero HTTP error rate in these 50-client cells. LK05 expects a missing-code response.

Seven local p95s fell below the published target in this 30-second run. Two of the seven were translations with negative source mappings. For CM01 and CM02, p95 on the sampled requests passing every assertion was 6.71 and 3.48 ms respectively. LK04 is within 3% of its target. EX08 clears its p95 target and has a slower p99, 108 versus 75 ms. EX03 clears both. All sampled VC01 calls, 99.9% of sampled VC02 calls, and 99.7% of EX07 calls were slower than their respective published p95s.

### Which inputs reach the tail?

Here a tail request took at least its case's observed p95. All 110,647 expansion timings were captured with their input, exact response total, number of rows returned and assertion outcome. Other operations used a random 6% sample. Counts from different dimensions within a case overlap.

| Case | What changes within the class at 50 clients |
| --- | --- |
| EX07 · Multi-system text | 3,956 of 3,969 requests exceeded the published 114 ms target. Even `count=10` had a 419 ms p95. The three-system combination was 31% of traffic and 150 of 199 tail calls. Its p95 was 594 ms. The two-system LOINC + RxNorm combination had a 903 ms p95 over 129 requests. |
| EX04 · VSAC | CommonLOINCLabCodes and MedicationBrandName made up 781 of 3,473 calls and 163 of 174 tail calls. Their p95s were 1,026 and 712 ms. Unfiltered 1,000-row requests had a 1,088 ms p95. Filtered 20-row requests were also expensive at 603 ms. |
| EX02 · Hierarchy filters | Plain `descendent-of` contributed 350 of 553 tail calls. The 441 requests for 1,000 rows had a 2,213 ms p95. The 8,161 requests for 10 rows still had a 221 ms p95 against an 82 ms class target. Improving only the largest pages would leave a wide gap. |
| EX05 · SNOMED intensional | Requests for 100 rows contributed 500 of 756 tail calls. Their p95 was 337 ms versus 150 ms for 10 rows and 1,299 ms for 1,000. Two attribute predicates in an AND had a lower p95 (146 ms) than one attribute (243 ms). The number of predicates alone is a poor cost estimate. |
| EX06 · RxNorm intensional | The 1,000-row requests were 883 of 17,084 calls (5.2%) and 733 of 855 tail calls (85.7%). A single term-type predicate contributed 769 of the 855. Ten-row requests had a 125 ms p95, still above the class target of 92 ms. |
| EX01 · Hierarchy pages | Local p95 was 321 ms at `count=1` and 569 ms at `count=1000`. Across offset groups 0–500 it ranged from 428 to 461 ms. Page width is a stronger discriminator in this pool. These offsets give little evidence about genuinely deep pagination. |
| EX03 and EX08 · Text | For EX03, totals over 10,000 accounted for 364 of 421 tail calls but only 795 of 8,408 requests. For EX08, totals above 100 accounted for 1,350 of 2,315 tail calls and only 2,711 of 46,291 requests. Terms, language, matching breadth and row demand remain useful even when a whole case clears p95. |
| VC01–03 · Validation | Code-only and code-plus-display had nearly identical p50/p95/p99. Their median was already 66–67 ms. Hierarchy membership had a 14 ms p95 across roots and its tail was much narrower in absolute time. The controlled code-by-code measurements below distinguish the wildcard operation. |
| Search and lookup | ValueSet canonical searches produced 166 of 199 sampled FS01 tail calls. In LK03, v3 ActCode generated 292 sampled tail calls from just 679 samples. In LK01 and LK02 the *median per-request fraction* of time spent waiting for worker admission among tail calls was 46% and 52%. This timing applies to successful sampled lookups. Expansion has no equivalent stage header in this build. |

Some expensive shapes recur almost deterministically. All 53 EX02 requests for 1,000 descendants of SNOMED concept 440131009 (Product manufactured as oral dose form) fell in the tail. Their median was 2.19 seconds and their p95 was 2.48 seconds. In EX06, all 449 requests for 1,000 RxNorm ingredients were in the tail, with a 560 ms p95. The 434 requests for 1,000 semantic clinical drugs had a 278 ms p95 even though their result pages contained more text. Recording the concept or property, page width and result density together is more informative than response size alone.

The three expansion cases with failed assertions returned empty expansions for some inputs. Their passing-only p95s were 276, 630 and 202 ms for EX02, EX04 and EX05. The earlier per-input audit found edition-dependent unmapped SNOMED replacements, explicitly unmatched IPS translations, empty SNOMED intersections and a VSAC substring versus token-prefix difference. The current all-response p95 includes those calls, and the raw summaries retain every failed check. [Case-level correctness audit](TX-BENCHMARK.md#untimed-semantic-checks)

### What load adds

The same executable ran shorter 10-second controls at 1, 10 and 50 clients, with request tracing disabled. Each cell below shows local p95 / published TermBox p95 in milliseconds. The full data include the local request count and throughput of each control. At one client, the loop has no competing benchmark requests. At 50, each duration includes worker admission, execution, serialization and loopback transfer. Differences between those cells cannot be assigned wholly to queueing.

| Case | 1 client | 10 clients | 50 clients |
| --- | --- | --- | --- |
| FS01 | 7.1 / 2.0 | 10.8 / 5.8 | 33.4 / 26.2 |
| LK01 | 0.9 / 0.8 | 12.5 / 3.4 | 22.6 / 13.7 |
| LK02 | 1.2 / 0.8 | 10.7 / 3.5 | 24.6 / 14.3 |
| LK03 | 3.3 / 0.6 | 5.2 / 3.0 | 16.0 / 15.8 |
| LK04 | 0.5 / 0.7 | 7.3 / 3.0 | 11.5 / 12.1 |
| LK05 | 0.3 / 0.7 | 2.7 / 3.5 | 6.1 / 13.5 |
| VC01 | 11.8 / 1.1 | 24.4 / 3.6 | 80.6 / 14.2 |
| VC02 | 12.3 / 1.6 | 17.7 / 3.7 | 80.3 / 13.5 |
| VC03 | 0.7 / 1.3 | 10.8 / 3.6 | 15.5 / 13.6 |
| EX01 | 54.2 / 38.0 | 132.7 / 73.2 | 517.1 / 274.7 |
| EX02 | 19.7 / 17.9 | 68.4 / 30.2 | 252.0 / 81.7 |
| EX03 | 44.0 / 80.4 | 71.8 / 196.2 | 239.2 / 436.6 |
| EX04 | 101.4 / 65.2 | 200.2 / 135.5 | 652.0 / 422.7 |
| EX05 | 14.3 / 6.8 | 57.2 / 15.8 | 205.2 / 62.4 |
| EX06 | 47.5 / 22.3 | 91.7 / 28.0 | 151.4 / 92.1 |
| EX07 | 44.8 / 41.6 | 172.4 / 31.7 | 537.2 / 114.0 |
| EX08 | 8.9 / 5.8 | 15.1 / 14.7 | 54.5 / 57.5 |
| SS01 | 0.3 / 0.6 | 6.4 / 2.7 | 7.4 / 10.9 |
| CM01 | 0.3 / 0.5 | 4.1 / 2.4 | 6.4 / 9.8 |
| CM02 | 0.3 / 0.5 | 0.6 / 2.4 | 3.6 / 9.7 |

EX07's local-to-published p95 ratios were **1.08× / 5.44× / 4.71×** at 1 / 10 / 50 clients. EX02's were **1.11× / 2.26× / 3.08×**. The local gaps widen with load. For whole-SNOMED validation, VC01 was already 11.78 ms at one client against 1.15 ms published. Both 50-client runs placed the same seven local p95s below the published targets. Cases close to their targets need more repetitions. The controls also differ in cache history, random inputs and duration.

### Controlled tests of the architecture

With one persistent connection, the same filter, edition and ordering, change only the number of requested rows. Cells are median loopback milliseconds over seven measured repetitions after an initial rotation. Requested counts were 0, 10 and 1,000. Every case preserved its exact total and the first ten ordered identities and displays across page sizes. The three provider totals for `chlor` sum to the combined total.

| Filter or selection | Exact total | Count 0 | Count 10 | Count 1,000 |
| --- | --- | --- | --- | --- |
| SNOMED descendants of Disease | 92,446 | 0.44 | 1.18 | 45.30 |
| RxNorm ingredient term type | 14,617 | 0.63 | 1.71 | 145.34 |
| VSAC common LOINC | 18,566 | 34.28 | 36.74 | 258.70 |
| VSAC medication brands | 33,340 | 49.89 | 51.03 | 87.13 |
| chlor SNOMED | 1,519 | 4.26 | 4.90 | 66.02 |
| chlor LOINC | 734 | 10.11 | 12.08 | 145.33 |
| chlor RxNorm | 10,523 | 117.00 | 117.28 | 160.21 |
| chlor all | 12,776 | 129.60 | 130.27 | 194.75 |

For `chlor`, RxNorm alone took 117 ms to count, and all three systems took 130 ms. The count alone exceeds the published 114 ms class target for this deliberately broad probe. RxNorm term type and SNOMED descendants already count cheaply. The cost appears when the same operation must emit many rows. VSAC incurs both a fixed cost before emitting any rows and a cost proportional to the page.

For point validation, 80 randomly selected SNOMED codes each went through seven request forms in shuffled order. On the same connection the median was **5.85 ms** for the implicit whole-SNOMED ValueSet and **5.88 ms** for an inline ECL wildcard. An inline whole-system include took **0.61 ms**, a direct CodeSystem validation **0.35 ms**, and inline and implicit Clinical finding ancestor queries **0.45 and 0.44 ms**. The two wildcard URL spellings and inline wildcard agreed on the boolean for all 80 codes, as did the two ancestor forms. These live examples identify the expensive expression. In the source, whole-SNOMED binds to ECL `*`, a point hierarchy probe can use the closure directly, and general membership can request a filter selection. Wildcard evaluation can construct the edition universe. An unrestricted include provides a timing control. Its semantics across inactive concepts and expressions need their own fixtures. [Definition binding](../../src/engine/compose.rs) · [Native probes](../../src/edition.rs) · [ECL evaluation](../../src/edition/ecl.rs)

## Publisher example traffic

The same executable replayed 15 R4 build chains and one R5 build, three times. Each repetition started a fresh server with a private session database. Calls retained their recorded client order and cache-ID behavior, using serial keep-alive HTTP. The R4 capture skipped the 206 R5 requests and one truncated body. R5 ran the 206 R5 calls. None of the executed records contains an original elapsed time. TermBox's publication gives no timings for these Publisher calls. The numbers here describe the local server with the Publisher terminology profile. [Replay method and corpus](REPLAY.md)

| Release / operation | Calls | Pass one p50 / p95 / p99, ms | p95 range over 3 passes, ms | Calls in workload tail¹ | Share of wall time |
| --- | --- | --- | --- | --- | --- |
| R4 · **All calls** | 3,534 | 0.3 / 3.9 / 18.7 | 3.89–3.99 | 177 | 100% |
| CodeSystem/$validate-code | 2,197 | 0.3 / 0.6 / 1.0 | 0.59–0.62 | 5 | 14.6% |
| ValueSet?search | 493 | 0.3 / 0.5 / 0.9 | 0.37–0.57 | 0 | 3.7% |
| ValueSet/$validate-code | 483 | 0.9 / 7.5 / 24.2 | 6.68–7.54 | 60 | 21.8% |
| ValueSet/$expand | 223 | 1.2 / 36.4 / 189.4 | 36.42–42.65 | 79 | 49.3% |
| ValueSet/$batch-validate-code | 48 | 1.1 / 13.0 / 56.5 | 13.03–16.24 | 11 | 4.5% |
| metadata | 40 | 0.3 / 11.0 / 11.5 | 8.50–10.98 | 17 | 3.1% |
| $cache-control | 38 | 1.5 / 3.8 / 12.8 | 3.79–4.11 | 1 | 1.8% |
| CodeSystem?search | 8 | 1.2 / 18.1 / 20.2 | 14.38–22.73 | 2 | 0.8% |
| CodeSystem/read | 3 | 8.0 / 8.1 / 8.1 | 8.12–13.42 | 2 | 0.3% |
| CodeSystem/$subsumes | 1 | 0.3 / 0.3 / 0.3 | 0.25–0.27 | 0 | 0.0% |
| R5 · **All calls** | 206 | 0.5 / 2.8 / 28.9 | 2.77–3.15 | 11 | 100% |
| ValueSet/$validate-code | 83 | 0.5 / 2.2 / 7.8 | 2.24–2.63 | 2 | 12.8% |
| CodeSystem/$validate-code | 40 | 0.4 / 0.9 / 2.8 | 0.87–0.99 | 1 | 3.3% |
| ValueSet?search | 38 | 0.8 / 1.6 / 1.7 | 1.57–1.86 | 0 | 5.3% |
| ValueSet/$expand | 25 | 0.4 / 151.9 / 190.4 | 151.90–162.83 | 5 | 72.7% |
| CodeSystem?search | 7 | 0.5 / 0.8 / 0.9 | 0.79–0.94 | 0 | 0.6% |
| $cache-control | 4 | 2.1 / 4.3 / 4.5 | 4.29–16.27 | 2 | 1.6% |
| metadata | 3 | 2.2 / 17.1 / 18.4 | 10.52–19.65 | 1 | 3.4% |
| CodeSystem/read | 3 | 0.2 / 0.2 / 0.2 | 0.23–0.37 | 0 | 0.1% |
| ValueSet/read | 2 | 0.3 / 0.4 / 0.4 | 0.33–0.39 | 0 | 0.1% |
| ValueSet/$batch-validate-code | 1 | 0.5 / 0.5 / 0.5 | 0.31–0.50 | 0 | 0.1% |

¹ The pass-one thresholds were 3.937 ms for R4 and 2.770 ms for R5. Ties are included. Rows with one to eight calls describe individual examples.

The two German medication builds contributed 1,493 of 3,534 R4 calls and just nine of the 177 tail calls in pass one. There were 1,553 CodeSystem validations reporting an unknown system, with zero in the tail. Reweighting the same observations so that each build contributes equally moves p95 from **3.94 to 8.66 ms**. Removing all 1,575 single validation results flagged as unknown-system moves it to **7.83 ms**. Both figures reweight or subset the recorded observations. The call-weighted distribution answers the question about this traffic file. The typical request mix of a deployment could be different.

- **ValueSet validation.** In pass one, the 274 canonical requests had a 1.71 ms p95. The 175 inline definitions first seen in their build had a 13.21 ms p95, and 56 crossed the workload p95. The 34 inline definitions sent previously had a 0.98 ms p95 and zero crossed it. Across the three passes the latter count stayed zero. “Previously sent” uses exact JSON content with object keys sorted, counting only earlier, executed top-level ValueSet arguments in that build. The server cache may have different reuse boundaries. Of 18 validations carrying `tx-resource`, 16 crossed the pass-one workload p95.
- **Expansion.** All 223 R4 requests supplied an inline ValueSet and requested 1,000 rows. Only 12 responses were at least 100 KiB, and all 12 crossed the workload p95. Of 42 filter-only roots, 39 crossed it. Whole-system roots had a 194 ms within-group p95. ISO 3166 country and subdivision includes accounted for 39 tail calls, compared with 21 for SNOMED and six for LOINC. A whole-LOINC request produced the largest response time in this pass at 203 ms. Of the 223 expansions, 170 returned a ValueSet, 51 returned HTTP 422 and two returned HTTP 400. Successful ValueSets alone had a 46 ms p95.
- **Batch and discovery.** Four R4 batches with over 100 entries had a 57.5 ms p95 and all four crossed the workload p95. Among 31 batches of ten or fewer, zero crossed it. All 17 TerminologyCapabilities responses crossed the tail boundary. Zero of the 23 CapabilityStatements did. Caching release- and catalog-specific terminology capabilities is measurable, but removing that operation time altogether would move aggregate p95 only from 3.94 to 3.75 ms.
- **R5.** The 25 expansions had p50 0.40 ms and p95 152 ms in pass one. Two whole-LOINC requests and two ICD-11 requests dominated the large-response end. This single-build sample has just 11 calls in its upper 5%, so individual calls strongly affect the estimate.
- **Correctness.** Strict normalized status-and-body comparison on pass one yielded 2,773 matches, 746 mismatches and 15 unavailable reference bodies on R4. Of the 177 R4 tail calls, 117 were mismatches. On R5 there were 170 matches and 36 mismatches. All three passes had the same per-release counts. The published synthetic checks test a narrower contract. Preserve and track the individual adjudicated cases when evaluating a new execution path. [Comparison rules](PUBLISHER-ADJUDICATION.md)

For a measure of leverage, keep each R4 call in place and replace the duration of a single class by zero. Making all CodeSystem validations free would move pass-one p95 from 3.94 to 3.88 ms. Making all ValueSet validations free gives 1.49 ms, making all expansions free gives 1.78 ms, and making both free gives 0.72 ms. Making *only first-observed inline validations* free gives 1.66 ms. Each calculation bounds the benefit obtainable by changing that class alone under the fixed serial mix.

### Why first-use inline requests are different

Three existing inline R4 validation requests were also sent in isolation with their original clinical parameters. Each trial used the same input without a session, in a fresh sealed session, and in a fresh mutable session. Each mode received the request twice. The table shows median **first / repeat** milliseconds across eight trials after a warm-up trial. Every response matched across modes after removing request timing diagnostics. The original trace contains more surrounding session state. This control varies how the same resource is admitted.

| Recorded validation request | Stateless | Sealed | Mutable |
| --- | --- | --- | --- |
| Danish MIME type | 0.34 / 0.32 | 0.40 / 0.39 | 6.93 / 0.45 |
| Taiwan language list, 56 codes | 1.58 / 1.41 | 1.98 / 1.80 | 7.41 / 1.81 |
| European document types, 6,401 listed LOINC codes | 20.28 / 15.76 | 17.81 / 16.39 | 34.27 / 23.31 |

The small MIME ValueSet incurs almost all its latency on first use in a mutable session. The 6,401-code LOINC list is expensive even when stateless. Making the session cheaper and making the definition cheaper to evaluate address different work. Today's session snapshot opens an immediate SQLite transaction, merges uploads for mutable sessions, enumerates bindings, and resolves cached handles or stored bodies. ValueSet binding clones the root representation and compiles the node graph. A stage trace can apportion the observed mode differences among persistence, copying and binding. [Session snapshot](../../src/session.rs) · [ValueSet binding](../../src/engine/compose.rs)

## Architecture I would build

The unit of reusable work is an edition fact or a bound predicate. An immutable edition segment can hold a code-to-ordinal dictionary, compact status and default-display columns, language-specific term postings, hierarchy and property postings, and ordering information. Existing SQLite editions, bitmaps and sidecars can be adapted one provider at a time. Release-specific FHIR responses still get assembled after binding. A session or request supplies a small private layer of definitions, supplements and overrides. Computed systems such as UCUM can expose membership directly and retain their existing rules for limited or incomplete enumeration. The design covers an anonymous query from any client as well as one referring to a named ValueSet.

1. **Make point membership a first-class provider operation.** Resolve a code once to an edition-local ID and keep a cheap fact record for activity, display and flags. Represent the universe as an ID domain, explicit lists as small sorted arrays or bitmaps, hierarchy relations as closure membership probes, and intersections as predicates on that ID. A compiled expression should be able to answer membership without producing an enumerable set. Add a richer fact projection only when validation, lookup, language, diagnostics or a supplement demands it. The current server already does this for several hierarchy probes. Start with the wildcard because equivalent input spellings isolate the gap and because VC01/02 need roughly a 5.5–5.8× reduction. Test inactive and post-coordinated concepts and explicit version overrides before promoting it.
2. **Compute exact cardinality independently of ranking and page retrieval.** For text, index distinct concept membership per matching description, retaining language, eligibility and scoring information. Implement an exact count without sorting every matching ID. Rank only the required window where scoring semantics allow it. For disjoint system slices add exact counts, seeking only into slices contributing rows. For overlapping includes/excludes use the same version-sensitive deduplication and display precedence as the exhaustive interpreter. For pages, keep display, code and common flags adjacent by ordinal, gather selected rows in bulk, and project richer FHIR properties or designations on demand. Maintain order separately from membership for explicit lists, ranked text and hierarchies. The current server already has sidecar indexes and direct page paths. The change is a provider interface that lets one slice finish the count without paying for ranking or hydration of the other slices. A broad word query needs language- and suppression-aware eligibility postings. Use sparse postings for rare terms and compressed bitmaps for dense sets. Ranking may retain a bounded top window where an exact count and stable order can be computed separately. This gives first-time terms a bounded amount of page work. The first benchmarks are EX07 at **114 ms**, EX06 at **92 ms** and EX02 at **82 ms**.
3. **Treat each ValueSet as a small expression over versioned facts, including at first use.** A package loader can prepare edition indexes. A request can bind an anonymous root directly to those same indexes. Keep the definition bytes, reusable parsed expression and bindings separate. For large explicit lists build membership and declared order together, and retain only annotations the caller may need. Share immutable subexpressions by normalized definition, resolved editions, release and applicable dependencies. For mutable sessions publish a durable revision and a read-only index of bindings. A request pins the revision once and resolves only referenced private resources. Sealed sessions and request-local definitions should share execution code. Acknowledge mutable uploads once their required changes are durable. Match invalidation to changed definitions, versions, overlays, language, and supplements. A whole-response cache keyed by the last query has little reach on the 175 first-use validations.
4. **Protect short queries by reducing work per admitted request.** Admission is visible in the lookup tail. Separate time spent queued, counting, ranking, finding page facts, encoding, and committing session revisions for the same request. Compare single-class capacity before changing worker allocation. Then inject cheap lookups into simultaneous broad expansions and large batches at fixed arrival rates. A different queue policy earns its place if cheap-query p95, heavy-query p95, completed throughput and rejections all improve together. Existing worker reservations and earlier mixed-load measurements provide a baseline. [Admission measurements](POINT-PERFORMANCE.md)

I would prototype **one provider and one session path** in the existing code. The provider would implement membership, count and ordered paging for the same selection. The session path would bind and publish a first-seen inline definition. For the provider experiment exercise the wildcard, `chlor`, and a 1,000-row RxNorm expansion. They separately expose membership, count and projection cost. For the second, replay the three isolated inline requests and then the entire trace. Use the current engine as a differential oracle for exact totals, member identity/order, output projections, warnings and response status across installed and inline definitions, supplements, and session revisions. Also track existing mismatches to the independent reference, particularly slow calls where even the current result differs.

Promote a candidate once repeated, held-out 30-second 1/10/50-client case runs beat the published p95 targets with unchanged or better correctness and throughput, and the serial replays improve both aggregate and within-operation tails. A useful first local R4 goal is p95 below 2 ms on all three replays, with improved p95 in both ValueSet validation and expansion. That is a proposed local target. Randomize arm order, keep edition hashes fixed, and include unseen definitions and search terms as well as warm repetitions. Record index size and build time, process memory, touched concept IDs, rows projected, queue delay and rejected requests. An implementation that accelerates `chlor` but still sorts 10,523 RxNorm IDs to count them has missed the architectural objective. A direct same-hardware competitive claim would also require a matched TermBox run.

## Measurement details

The benchmark target is TermBox v0.10.1-SNAPSHOT on Apple's eight-core M3 with 24 GB RAM and Docker Desktop limited to eight CPUs and 20 GB. Rust and k6 shared native Linux on a six-core, 12-thread Ryzen 5 3600. The benchmark profiles matched LOINC 2.82, March 2026 RxNorm and all seven FHIR package versions. International, US and UK SNOMED were 20260701, 20250901 and 20230412 locally versus 20260201, 20260301 and 20260211 in Round 0. The Publisher profile uses the project's replay editions, including LOINC 2.83. Hardware, content, cache state and measurement duration can all affect rankings. The published TermBox timing data end at per-case quantiles for each load level. Request-shape and Publisher distributions in this report come from the local runs. [Published datasets](https://healthsamurai.github.io/tx-benchmark/data/) · [Local benchmark configuration](TX-BENCHMARK.md#terminology-data)

Rust executable SHA-256 was `5c03072702d7d324f57fa218d28066b6152be832b4a48a58b6e254f249b9d1a7`. The benchmark generators, input pools and assertions came from upstream commit `78bdffa769e21ac5d654f5dad412d1becf9d7e57`. The principal run added observational tracing in the common runner. It passed 20 of 20 preflights, warmed for five seconds at ten clients, and ran successive cases on one process without deliberate inter-case pauses. k6 duration covers send, wait and receive. Per-input tracing covered all expansions and sampled other cases before sending, and parsed/logged sampled bodies after k6's request timer. The driver and server compete for the same host and closed-loop throughput includes driver work between requests. The independent shorter controls disable this tracing. Percentiles for replay and request subgroups use linear interpolation. The three replay passes are repeated observations of the same calls. Small subgroups and runs close to a target warrant controlled repeats.

[Full numbers, cohorts, controls and counterfactuals](../../benchmarks/tail-latency.json.gz) · [Run directory with manifests, scripts, raw timings and comparisons](../../../.agent-scratch/fhirsmith-next/runs/p95-workloads-0LxU21)
