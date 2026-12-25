# Architecture experiment results

The follow-up combines the most promising mechanisms in one build and checks the resulting answers against source data, a second implementation and live tx-dev. [Combined architecture decision and 20-case scorecard](ARCHITECTURE-DECISION.md)

**Against published TermBox p95 at 50 clients, our current server was faster in 8 of 20 cases, the recommended bulk SQLite prototype in 14, and the aligned mapped prototype in 15.** Of those wins, 6, 10 and 11 respectively had zero failed benchmark assertions. The mapped prototype’s additional win, package lookup, cleared the target in only one of three runs. Both prototypes beat the published target on hierarchy paging, RxNorm filtered expansion and whole-SNOMED validation. Both still trail on multi-system text search and positive SNOMED and LOINC lookups. Hardware and SNOMED editions differ. The Publisher and mixed-load replays have local measurements only. [All 20 cases](#published-termbox-comparison) · [Published TermBox results](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/)

**Adopt projection-aware bulk reads over the existing SQLite editions for eligible requests. Keep a mapped relationship index as a selective option for graph-heavy workloads. Keep the current session and admission defaults.** The strongest recurring gain came from asking the provider for exactly the fields needed for a page or membership answer. It works for newly supplied inline ValueSets as well as installed definitions and preserves caller-selected counts. The changes remain experimental patches.

| Decision | Evidence |
| --- | --- |
| Prioritize bulk SQLite (C) | At 50 clients, C served hierarchy pages in 51 ms p95 against TermBox’s 275 ms and RxNorm filtered expansions in 29 ms against 92 ms. At 800 mixed requests/s, C served all 12,000 at 20 ms p95. The current engine (A) served 7,135 at 314 ms. No new edition index is required. |
| Use mapping selectively | With an extra million unrelated links, a three-hop query took 2.5 µs on mapped core (D) against 56 µs on C. For the three-edition cold HTTP stream, the aligned mapped provider (E) took 33 ms at p95 against 17 ms on C. E also requires about 990 MiB of additional files across 13 editions. |
| Give Publisher its own priority | On the complete serial workload, median overall p95 was 5.20 ms on A, 5.27 on C and 5.79 on E. The bounded session cache also missed the 2 ms R4 target. For the next experiment, give first-use inline binding its own budget and keep both the 1,000-row LOINC pages and the small multilingual expansions as regression checks. |

**How much validation was enough?** Three paired runs of 125 fixed requests already showed the direction of the SQLite gain. A full Publisher replay caught the limit of that result. For the next architectural idea, publish those two results and a representative regression case first. Run the wider matrix only if it could change the choice. Here the 50-client matrix and targeted repeats are complete. We stopped the secondary sweep after 37 of 40 finalist cells at 10 clients and one of 40 at one client. The full historical baseline at those loads remains available.

![Published TermBox comparison and fixed-arrival latency and completion](../../benchmarks/architecture-experiments.png)

[Portable numerical results](../../benchmarks/architecture-experiments.json.gz) · [Matched query patterns and per-input distributions](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/input-synthesis/REPORT.md) · [Proposal](ARCHITECTURE-EXPERIMENTS.md) · [Frozen source and host](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/kickoff.json)

## Completed observations

- The archived reference executable and local release have the same SHA-256. The 125 development requests cover all 20 Round 0 cases, mixed-system inline definitions, translation and batches. Arm B matched all 125 normalized full responses and statuses. Three fresh baseline processes on the serial fixed stream gave p95s of 25.47, 29.55 and 22.99 ms. A change of a few milliseconds in a single mixed-stream run is inconclusive. [Frozen workload](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/fixtures-v2/freeze.json) · [Baseline repetitions](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/aa-serial) · [B response checks](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2/smoke-b/coverage.json)
- Six graph queries agreed with a separately written relational oracle on the baseline, including a three-hop path, a 48-source query, reverse traversal and a case where two facts must belong to the same role group. The full holdout also exercises inline imports and exclusions, competing displays, a private supplement, edition switches, a computable UCUM expression and exact page counts. Four additional Publisher builds supplied 208 routed requests. Of those, 160 matched the historical server, 35 differed and 13 historical response bodies were unavailable. Candidate comparisons track those identities individually. [Synthetic reference](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/evaluation-reference-v2/rep-0/summary.json) · [Publisher reference ledger](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/evaluation-publisher/historical-ledger.ndjson.gz)
- On the reference engine at 400 offered requests/s, reserving four of eight workers for short work reduced lookup p95 from 13.0 to 7.3 ms. Across three repetitions it completed all 2,100 lookups, up from 2,028, but completed only 731 of 900 text searches, down from 813. At 800/s it completed 9,507 of 12,000 requests overall, up from 7,135, while text-search completions again fell. These are scheduled-arrival timings on a fixed synthetic mix. The worker policy changes who gets served. [Driver, admission patch and per-request data](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w7)

## Published TermBox comparison

The current engine came in below the published 50-client TermBox p95 in **8 of 20** cases. The typed projection with bulk SQLite reached **14 of 20**, the core-only mapped backend **9 of 20**, and the aligned mapped backend **15 of 20**. Restricting the count to cases with zero failed upstream assertions gives 6, 10, 7 and 11 respectively. TermBox ran on different hardware and SNOMED editions. Treat these as external targets. The A–E comparisons use the same local host and original request generators.

Each row is a separate 30-second, 50-client workload. Times are milliseconds. The C and E columns give p95 / p99 / requests per second. Failed checks are assertion counts, and the number of checks grows with throughput. The CSV includes per-arm requests, passed checks, HTTP error rates, p50 and exact timing values. [All measured local loads and rates](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/round0.csv) · [Published TermBox breakdown](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/)

| Case | TermBox p95 | A p95 | D p95 | C · p95 / p99 / req/s | E · p95 / p99 / req/s | Failed checks C / E |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| FS01 · Resource search | 26.2 | 29.4 | OOM | 29.5 / 38.4 / 2,512 | 29.4 / 36.9 / 2,384 | 0 / 0 |
| LK01 · SNOMED lookup | 13.7 | 18.9 | 17.3 | 18.3 / 28.9 / 4,241 | 17.2 / 27.6 / 4,602 | 0 / 0 |
| LK02 · LOINC lookup | 14.3 | 20.6 | 19.5 | 20.6 / 29.0 / 3,511 | 18.8 / 26.6 / 3,911 | 0 / 0 |
| LK03 · Package lookup | 15.8 | 16.8 | 16.0 | 16.4 / 21.7 / 4,980 | 15.4 / 20.5 / 5,230 | 0 / 0 |
| LK04 · RxNorm lookup | 12.1 | 10.2 | 10.0 | 10.3 / 16.4 / 8,885 | 10.3 / 15.7 / 9,317 | 0 / 0 |
| LK05 · Missing SNOMED code | 13.5 | 5.2 | 3.0 | 5.2 / 15.6 / 17,435 | 2.9 / 6.6 / 33,627 | 0 / 0 |
| VC01 · Whole SNOMED, code | 14.2 | 72.7 | 19.6 | 13.6 / 23.3 / 6,748 | 10.3 / 19.6 / 8,000 | 0 / 0 |
| VC02 · Whole SNOMED, display | 13.5 | 78.2 | 11.4 | 11.7 / 21.2 / 7,043 | 11.7 / 20.5 / 7,274 | 0 / 0 |
| VC03 · Is-a membership | 13.6 | 12.8 | 11.2 | 12.7 / 22.1 / 6,211 | 11.0 / 20.3 / 7,411 | 0 / 0 |
| EX01 · Hierarchy page | 274.7 | 407.7 | 410.4 | 51.1 / 61.0 / 1,424 | 29.0 / 35.0 / 2,439 | 0 / 0 |
| EX02 · Hierarchy filters | 81.7 | 254.2 | 207.9 | 22.0 / 38.3 / 3,973 | 17.2 / 29.4 / 4,949 | 470 / 601 |
| EX03 · Text search | 436.6 | 214.6 | 205.8 | 168.7 / 322.5 / 410 | 176.0 / 327.4 / 403 | 0 / 0 |
| EX04 · Listed ValueSets | 422.7 | 558.6 | 545.8 | 451.5 / 560.1 / 163 | 455.0 / 599.6 / 159 | 44 / 31 |
| EX05 · Intensional filters | 62.4 | 216.2 | 179.6 | 18.1 / 29.5 / 4,559 | 14.7 / 21.8 / 5,759 | 857 / 1,067 |
| EX06 · RxNorm filters | 92.1 | 159.4 | 172.1 | 29.1 / 41.9 / 3,593 | 20.2 / 29.3 / 4,960 | 0 / 0 |
| EX07 · Multi-system text | 114.0 | 482.4 | 492.5 | 160.8 / 259.8 / 397 | 147.5 / 243.0 / 436 | 0 / 0 |
| EX08 · Combined filters | 57.5 | 48.4 | 45.6 | 26.4 / 62.1 / 2,500 | 24.1 / 59.8 / 2,767 | 0 / 0 |
| SS01 · Subsumption | 10.9 | 6.5 | 5.5 | 6.4 / 15.5 / 14,057 | 5.4 / 15.0 / 16,544 | 0 / 0 |
| CM01 · SNOMED translation | 9.8 | 5.6 | 5.5 | 5.5 / 15.1 / 16,081 | 5.5 / 15.2 / 15,990 | 12,738 / 12,601 |
| CM02 · Package translation | 9.7 | 3.0 | 3.1 | 3.0 / 4.6 / 32,263 | 3.0 / 4.4 / 33,076 | 13,516 / 13,906 |

The original A, C and D processes exhausted their combined server/driver 8 GiB cgroup during FS01 after 19 successful cells. The table uses fresh-process FS01 timings for A and C. D also exhausted 8 GiB on its fresh retry and has no eligible 30-second latency. E finished FS01 in the original sequence. The omitted partial observations ran for 16–24 seconds. At a matched 12 GiB budget all four fresh processes completed FS01. Their p95s were 32.36, 30.89, 32.00 and 31.13 ms on A, C, D and E respectively, all above the published 26.2 ms. E also completed a fresh 8 GiB run at 29.17 ms. [Interruption and restart ledger](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/incomplete/manifest.json)

All four arms passed the 20 upstream preflight checks. For a request-identity control, we replayed all 20 distinct assertion-failing inputs found in the archived sample. C, D and E returned the same full normalized status and body as A on all 20. That preserves the existing limitations. The randomized series cannot identify every unsampled failing input, so a faster failing case needs separate interpretation. [Matched failure-input checks](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/identity) · [Source and host settings](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/method.json)

The failed checks count repeated requests. A separate audit compared all 658 translation inputs with the installed source maps. All decisions and targets agreed, including six SNOMED codes with no replacement and six IPS entries explicitly marked unmatched. The benchmark expects a positive translation on every request. For EX02 and EX05, independent queries on two SNOMED editions found zero members for the condition pairs that failed the nonempty check. EX04 exposed a user-visible search difference on one of the 116 pool inputs. The filter `triptan` occurs inside 158 display strings and at the beginning of zero words. Our word-prefix search returned an empty expansion. The exact published SNOMED edition and the complete TermBox response bodies were unavailable for an answer-by-answer comparison. [Per-input semantic audit](TX-BENCHMARK.md#untimed-semantic-checks)

Two additional 50-client trials per finalist repeated the hierarchy-page, wildcard validation and package lookup cases. For hierarchy pages, C measured 51.1 / 37.8 / 37.4 ms and E measured 29.0 / 29.0 / 29.2. For wildcard code validation C measured 13.6 / 10.6 / 10.5 ms and E measured 10.3 / 10.2 / 10.2. In package lookup E crossed the 15.8 ms external target once in three runs. The headline count therefore includes a borderline outcome. [Repeated 30-second trials](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/rechecks.log) · [Final coverage and excluded partial trials](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/coverage-final.json)

The bulk provider served the fields needed for the requested result on 47 of 48 development expansions, including mixed, inline and imported definitions. Its 125/125 full-response checks passed. Arm B improved wildcard membership, but its warm CPU and allocation savings disappeared when those two validation cases were excluded. B still carries strings and general FHIR objects in several engine stages. [Provider coverage and costs](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2/W3-W4.md)

A second mapped variant, E, runs the same projected reads and planners as C and maps the corresponding word and stem indexes, RxNorm equality postings and LOINC status fields. Its first importer dropped REAL-backed integral concept IDs. A development request for RxNorm trade names caught the missing page. The corrected importer checked all 824,064 RxNorm equality postings against the source and kept that case as a regression. Only the corrected dataset is eligible for comparisons. [Mapped dataset verification](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w5/aligned/verified-v2.json)

## Where time went in the tail

Profiling the same requests across processing stages explains why one storage change can have different effects across the workload. In the slowest 5% of R4 expansions, median request time was 127.55 ms and reading response facts took 103.71 ms. For the 25 slowest R4 ValueSet validations the corresponding numbers were 12.11 ms total and 6.48 ms obtaining the session snapshot. For the three slowest ValueSet batches, reading facts took 46.76 ms out of 64.07 ms with 1,812 edition SQL statements at the median. These diagnostics come from one traced replay. Median stage times need not add to the median total. All 3,740 responses matched A. [Publisher traces and stage findings](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/w2/FINDINGS.md)

At 50 clients in the fixed workload, the median admission share among the 38 requests at or above the mixed p95 was 44.7%. Within the SNOMED text-search tail, ranking alone took a median 396 ms. In the multi-system text tail reading facts took 257 ms. The installed VSAC definition tail spent 131 ms binding definitions and 127 ms selecting members. On a separate warm diagnostic, C reduced worker CPU from 5.79 to 4.12 ms per request and allocation volume from 6,190 to 3,929 KiB. Excluding the two wildcard validation cases, CPU was 5.80 ms for A and 4.52 ms for C. That effect spans several operations. [Paired diagnostic and instrumentation overhead](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/w2) · [Provider CPU, allocation and SQL counters](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2/W3-W4.md)

Three paired fresh-process runs of the 375-call development stream produced p95s of 24.75 / 24.02 / 31.50 ms for A and 16.61 / 14.49 / 14.40 ms for C. Every response matched. Overall p99 varied from 104.66 to 115.15 ms on A and 104.21 to 108.02 ms on C. Ranking and binding remained expensive after reducing the amount of data retrieved for a page. [Per-run and per-case distributions](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2/W3-W4.md)

On matched individual inputs, an 800-row hierarchy page fell from 24.8 ms on A to 4.0 ms on C. The one-row page stayed between 0.6 and 0.8 ms across arms. A multi-system search returning 351 rows took 60.8 ms on A and 11.8 ms on C. By contrast, a term with 65,365 total matches cost 110.6 ms on A and 121.3 ms on C even though the caller requested just 20 rows. These are medians across fresh processes of the slowest of three calls for the same input. Each pair preserved the requested count, total, order and response. [Full answers and per-request timings](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2)

## Serial Publisher replay

| Median overall p95 across three fresh processes | A · current | C · bulk SQLite | E · aligned mapped |
| --- | ---: | ---: | ---: |
| 3,740 development calls, 15 R4 builds and one R5 build | 5.20 ms | 5.27 ms | 5.79 ms |
| 208 held-out calls, four other builds | 13.36 ms | 13.93 ms | 13.99 ms |

The twelve E comparisons against A and C preserved each full normalized response, status, skip and historical verdict. Full-development R4 p95 on C and E was 5.31 and 5.84 ms. Both exceed the proposed 2 ms target. Neither ranks consistently ahead on the complete traffic distribution. In the Belgian allergy build, two first-seen inline SNOMED definitions requested English or multilingual designations and a maximum of 1,000 entries. The responses returned three and 34 concepts. In the first two E runs these requests set the held-out R4 expansion tail. The difference disappeared in the third run. Keeping actual counts, request sequence and designation flags made the regression visible. [Serial A/C/D comparison](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2/PUBLISHER.md) · [Aligned E comparison](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/aligned-publisher/RESULTS.md) · [Exact holdout requests and ranks](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/aligned-publisher/HELDOUT-R4-EXPANSIONS.md)

## Concurrent Publisher clients

One ordered chain per client ran concurrently, with identical worker budgets and the releases starting together. Across the four arms, all 44,880 served responses matched baseline, with zero rejections and timeouts. Median run p95s for R4 overall were 17.88 ms on A, 18.28 ms on C, 17.49 ms on D and 18.53 ms on E. R4 expansions improved from 86.53 ms on A to 74.78 ms on C and 76.18 ms on E. The R5 expansion p95 went the other way, from 269.98 ms on A to 287.79 ms on C and 359.46 ms on E, even though R5 overall improved on E. Each R5 trial contained just 25 expansions. E ran in a later block, and the magnitude varied by repetition. [All per-trial and per-operation results](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/w7-publisher/FINDINGS.md) · [Aligned mapped arm](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4/w7-publisher/ADDENDUM-E.md)

## Multi-hop property queries

Indexed memory mapping preserved the six graph answers and improved traversal speed in this experiment. We added 262,144 and then 1,048,576 active SNOMED links between unrelated concepts in separate copies of the same edition. Sources and reachable targets of the test queries were excluded from the added links. The three-hop query still visited three source concepts and six eligible ID edges in total. The broader two-hop query visited 81 source concepts and 109 eligible edges. Both returned their complete independently calculated result sets at every size.

The table gives median run p95 in **microseconds**, measured at the provider interface. It includes parsing the ECL expression and converting the result IDs back to codes. Each cell has three repetitions of 160 warm executions. HTTP response times and application caches are measured separately. [Inputs, exact visited frontiers and growth generator](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w5/scaling) · [Full six-query distribution](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/graph.json)

| Query | Bulk SQLite, original | Bulk SQLite, +1M edges | Mapped core, original | Mapped core, +1M edges |
| --- | ---: | ---: | ---: | ---: |
| Sparse three-hop path | 51.2 | 56.2 | 2.6 | 2.5 |
| Broader two-hop path | 438.9 | 454.7 | 81.1 | 78.4 |
| Reverse attribute | 121.8 | 123.2 | 4.7 | 4.6 |
| Two predicates matching the same role group | 67.6 | 70.7 | 4.5 | 4.5 |

The storage design uses per-concept offset ranges for incoming and outgoing edges and retains the role group and literal type. That gives a concrete implementation path for reasonably fast property traversal. These measurements cover the supported ECL front end. Full VCL parsing and paths with substantially greater reachable fan-out remain open.

## Fixed-arrival mixed load

At **800 offered requests/s**, both projected providers completed every one of 12,000 requests under the existing admission policy. The current server completed 7,135. This removes the main incentive to change scheduling for this workload. The table reports the median successful-request p95, timed from scheduled arrival across three five-second bursts, and total correct completions. Every arm passed the complete recovery probe after overload. [Per-class completion, p95, rejections and late-send distributions](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/mixed-summary.json)

| Provider, current admission | 400/s p95 | Correct / 6,000 | 800/s p95 | Correct / 12,000 |
| --- | ---: | ---: | ---: | ---: |
| A · current engine | 294.2 ms | 5,666 | 313.6 ms | 7,135 |
| C · bulk SQLite | 18.3 ms | 6,000 | 19.8 ms | 12,000 |
| D · mapped core | 261.7 ms | 5,787 | 285.4 ms | 7,632 |
| E · aligned mapped | 17.4 ms | 6,000 | 17.4 ms | 12,000 |

With C held fixed, the reservation policy produced a 20.3 ms p95 at 800/s with exactly the same completions. A second driver deferred full-response verification until after receiving the burst, lowering median p95 send lateness to about 1.05 ms. At 800/s it reproduced A at 315.0 ms with 7,270 completions and C at 18.3 ms with all 12,000. At 1,600/s C completed 16,813 of 24,000, A completed 8,436, and both started rejecting. These are capacity results for this arrival mix, worker budget and burst length. The all-LOINC R5 Publisher expansions show why deployment-wide capacity estimates need additional workloads.

## Cold access, memory and edition build cost

The mapped provider trades first-touch latency for faster warm reads on this three-edition stream. The test interleaved SNOMED, LOINC and RxNorm lookups, hierarchy validation and filtered expansion. The 30 distinct requests were repeated four times per process. Linux reported **zero resident pages** for both the private database files and mapped files immediately before the first cycle. The table gives the median of three run p95s under the same 8 GiB limit. Every response matched. [Residency, faults, HTTP timings and cgroup counters](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/cold.json)

| Provider | First cycle p95 | Fourth cycle p95 | Major faults in first cycle |
| --- | ---: | ---: | ---: |
| B · typed SQLite | 19.3 ms | 2.1 ms | 325 |
| C · bulk SQLite | 17.0 ms | 1.1 ms | 284 |
| D · mapped core | 33.7 ms | 1.4 ms | 755 |
| E · aligned mapped | 33.0 ms | 1.0 ms | 730 |

After the fourth cycle, C had 4,259 MiB proportional resident memory and E had 4,290 MiB. Both retained about 4,234 MiB of anonymous private dirty pages on this package-heavy profile. E had approximately 35 MiB resident from the private mapped files and 16 MiB from the private SQLite files. The measurements identify where memory resides. Finding which catalog structures own it requires another experiment. Across 13 clinical editions, the additional mapped files totalled 839 MiB on D and 990 MiB on E, with approximately 51 and 58 seconds of importer work respectively on this host. SQLite and unmapped source artifacts are still required. [File digests, per-edition costs and importer](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w5/receipt.json)

## Inline definitions and session binding

Keep the current binding behavior as the default. The four-way session experiment used 15 R4 client chains and one R5 chain. In the final contiguous block, R4 overall p95 was 4.10 ms on the control, 3.95 ms with revision binding, 3.91 ms with explicit-list reuse, and 3.97 ms with both. The target was below 2 ms. The combined change lowered R4 expansion p95 by 6–17 ms in every block and raised R5 expansion p95 by 4–6 ms in every block. For an inline ValueSet on first observation, even the direction of the R4 validation effect changed between blocks. The cache hit rates were 92.7% of session snapshots and 75.8% of nonempty authored lists. That leaves a first-use binding problem worth investigating. This trial exercised bounded reuse of explicit lists. General dependency-aware execution of a new inline compose expression remains open. [Detailed cohort distributions, memory and concurrent safety checks](../../../.agent-scratch/fhirsmith-next/runs/arch-w6-rghSRQ/W6-RESULTS.md)

## Owners and handoffs

| Work | Owner | Handoff |
| --- | --- | --- |
| W1 and W2 · Fixtures and attribution | Fixtures agent | Frozen inputs, independent graph oracle, held-out Publisher reference, A/A distributions and per-request tail attribution complete. [Run](../../../.agent-scratch/fhirsmith-next/runs/architecture-fixtures-4027d4) |
| W3 and W4 · Typed execution and bulk SQLite | Typed execution agent | Runnable B and C, SQL projection and ordered windows, paired fixture runs and full serial Publisher comparisons. [Run](../../../.agent-scratch/fhirsmith-next/runs/arch-w3-SgICR2) |
| W5 · Mapped edition | Coordinator | Reproducible importer and runnable D for dictionaries, core facts, closure probes and grouped forward/reverse SNOMED links and typed literals. Thirteen ordinary clinical editions imported. Ranking, text indexes and other SQL fallbacks stay live. [Importer, files and comparisons](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w5) |
| W6 · Inline definitions and sessions | Sessions agent | All 12 deployments complete. All 44,880 normalized responses preserved baseline semantics. [W6 results and rerun commands](../../../.agent-scratch/fhirsmith-next/runs/arch-w6-rghSRQ/W6-RESULTS.md) |
| W7 · Concurrency | Coordinator and fixtures agent | Fixed-arrival, reservation and concurrent Publisher comparisons complete. [Fixed arrival](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w7) |
| W8 · Evaluation | Coordinator | All 20 cases at 50 clients, selected lower loads, three targeted cases repeated twice, held-out HTTP and Publisher checks, cold pages and graph growth. [Round 0 and held-out runs](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8) |

[Reproduction guide and local artifact layout](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/REPRODUCE.md)
