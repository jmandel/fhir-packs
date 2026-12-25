# Target architecture for the terminology server

Use immutable terminology editions with indexed SQLite reads as the primary store. Resolve each query against its own view of editions, inline resources and session overlays. Pass concept IDs and requested fields across the provider boundary. Reuse work at the narrowest level where the inputs and the meaning of the result are immutable. The combined prototype exercises these decisions through the R4 and R5 HTTP server. The published 50-client Round 0 p95s are the performance targets. [Published benchmark](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/) · [First-round comparison and architecture alternatives](ARCHITECTURE-EXPERIMENT-RESULTS.md)

## Integrated implementation

The integrated Rust server finished below the published TermBox p95 in **20 of 20 cases** at 50 clients on the local host. All 1,984 source-adjudicated inputs passed, as did all 1,008 captured responses in the 20-family mixed workload and all 284 fixed calls. The standalone VSAC adapter feeds current and historical ValueSets through the ordinary resource catalog. The production catalog index left all 3,948 Publisher responses identical to the previous Rust build; 491 of them differ from FHIRsmith ([STATUS.md](../../STATUS.md) has current counts). Its held-out R5 p95 increased in the matched replay, while p99 improved. [Current Round 0 scorecard](IMPLEMENTATION-PLAN.md#round-0-scorecard) · [Publisher distributions](IMPLEMENTATION-PLAN.md#publisher-performance) · [Large installed catalog experiment](IMPLEMENTATION-PLAN.md#large-package-catalog-experiment)

## Published TermBox targets

The table below records the historical architecture prototype before the search corrections.

**Our Rust architecture prototype won on latency in all 20 cases.** The existing Rust engine beat the same published targets in 8 of 20 cases in the earlier local run. The table compares the new prototype’s 20 GB run with Health Samurai’s published TermBox results. [Earlier engine results](ARCHITECTURE-EXPERIMENT-RESULTS.md#published-termbox-comparison) · [Published TermBox measurements](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/)

Lower p95 is better. Each row measures the time by which 95% of requests of that type finished at 50 concurrent clients. For multi-system text search, **our Rust prototype took 52.37 ms** and **TermBox took 114.04 ms**. Our p95 was 61.67 ms lower, a 54.1% reduction relative to TermBox. The percentage in each row uses TermBox as the denominator.

| Case and query | Our Rust prototype p95 (ms) | Published TermBox p95 (ms) | Latency winner | Reduction from TermBox p95 |
| --- | ---: | ---: | --- | ---: |
| FS01 · CodeSystem and ValueSet search | 24.02 | 26.23 | Rust prototype | 8.4% |
| LK01 · SNOMED lookup | 8.39 | 13.69 | Rust prototype | 38.7% |
| LK02 · LOINC lookup | 4.31 | 14.30 | Rust prototype | 69.9% |
| LK03 · Package-code lookup | 2.68 | 15.76 | Rust prototype | 83.0% |
| LK04 · RxNorm lookup | 2.82 | 12.07 | Rust prototype | 76.6% |
| LK05 · Unknown SNOMED lookup | 5.04 | 13.53 | Rust prototype | 62.8% |
| VC01 · Validate SNOMED code | 10.07 | 14.19 | Rust prototype | 29.1% |
| VC02 · Validate SNOMED code and display | 11.29 | 13.50 | Rust prototype | 16.4% |
| VC03 · Validate is-a membership | 12.13 | 13.56 | Rust prototype | 10.6% |
| EX01 · Page SNOMED hierarchy | 33.77 | 274.71 | Rust prototype | 87.7% |
| EX02 · SNOMED hierarchy filters | 19.48 | 81.71 | Rust prototype | 76.2% |
| EX03 · SNOMED text filter | 11.78 | 436.59 | Rust prototype | 97.3% |
| EX04 · Listed VSAC expansions | 233.67 | 422.67 | Rust prototype | 44.7% |
| EX05 · SNOMED intensional filters | 16.44 | 62.41 | Rust prototype | 73.7% |
| EX06 · RxNorm intensional filters | 24.09 | 92.06 | Rust prototype | 73.8% |
| EX07 · Multi-system text filter | 52.37 | 114.04 | Rust prototype | 54.1% |
| EX08 · Combined SNOMED filters | 26.55 | 57.52 | Rust prototype | 53.8% |
| SS01 · SNOMED subsumption | 6.33 | 10.86 | Rust prototype | 41.7% |
| CM01 · SNOMED replacement map | 5.17 | 9.80 | Rust prototype | 47.3% |
| CM02 · Package ConceptMap | 2.87 | 9.67 | Rust prototype | 70.3% |

**Correctness.** Fifteen cases passed every timed benchmark assertion. The other five (EX02, EX04, EX05, CM01 and CM02) include inputs where the script requires a nonempty expansion or positive translation and the source-data audit supports an empty or negative answer. A separate 50-client replay checked 1,008 responses across all 20 cases against independent expected fields and found zero disagreements. Additional text-search probes found wrong SNOMED leading-zero matches and generic CodeSystem membership and ranking differences. [Search mistakes, source adjudication and the three-engine comparison](TEXT-SEARCH-CORRECTNESS.md) · [Benchmark correctness checks and limits](#adjudicating-benchmark-failures)

**Test conditions.** The prototype completed 7,552,307 requests across 20 separate 30-second workloads on one continuously running server. Rust and k6 together peaked at 11.87 GB. The local comparison used a 20 GB budget. The published host assigned 20 GB and eight CPUs to Docker. Hardware and SNOMED editions differed. [Run settings and raw results](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/published-budget) · [TermBox host](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/) · [TermBox Compose](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/servers/termbox/docker-compose.yaml) · [PostgreSQL settings](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/servers/termbox/postgresql.conf)

<details>
<summary>Earlier Rust versions, 8 GiB stress results and raw assertion counts</summary>

The original Rust server, bulk SQLite prototype and 8 GiB stress run used a locally chosen 8 GiB budget. The last column counts failed assertions in the primary 20 GB prototype run. All timing columns give p95 in milliseconds. [Machine-readable results](../../benchmarks/architecture-decision.json)

| Case | Earlier Rust server | Rust bulk SQLite | Rust prototype at 8 GiB | Rust prototype at 20 GB | Failed assertions at 20 GB |
| --- | ---: | ---: | ---: | ---: | ---: |
| FS01 | 29.38 | 29.49 | Run interrupted | 24.02 | 0 |
| LK01 | 18.94 | 18.27 | 3.94 | 8.39 | 0 |
| LK02 | 20.60 | 20.57 | 5.92 | 4.31 | 0 |
| LK03 | 16.78 | 16.42 | 2.71 | 2.68 | 0 |
| LK04 | 10.24 | 10.28 | 3.03 | 2.82 | 0 |
| LK05 | 5.24 | 5.20 | 5.27 | 5.04 | 0 |
| VC01 | 72.69 | 13.58 | 10.41 | 10.07 | 0 |
| VC02 | 78.25 | 11.71 | 11.37 | 11.29 | 0 |
| VC03 | 12.84 | 12.74 | 13.11 | 12.13 | 0 |
| EX01 | 407.70 | 51.10 | 33.92 | 33.77 | 0 |
| EX02 | 254.23 | 22.01 | 19.43 | 19.48 | 562 |
| EX03 | 214.56 | 168.72 | 12.26 | 11.78 | 0 |
| EX04 | 558.64 | 451.51 | 227.61 | 233.67 | 97 |
| EX05 | 216.21 | 18.07 | 17.37 | 16.44 | 938 |
| EX06 | 159.39 | 29.09 | 25.13 | 24.09 | 0 |
| EX07 | 482.38 | 160.81 | 61.66 | 52.37 | 0 |
| EX08 | 48.38 | 26.43 | 26.91 | 26.55 | 0 |
| SS01 | 6.48 | 6.38 | 6.76 | 6.33 | 0 |
| CM01 | 5.57 | 5.49 | 5.68 | 5.17 | 13,408 |
| CM02 | 3.00 | 3.04 | 3.06 | 2.87 | 14,175 |

</details>

## Data structures and execution

For VC03, the narrowest 8 GiB timing margin was hierarchy membership validation. The first p95 was 13.11 ms. Two fresh-process repeats returned 12.42 and 12.82 ms against a 13.56 ms published target. [First repeat](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/repeat-vc03-1/results/repeat-vc03-1/candidate/benchmark/VC03_vus50.json) · [Second repeat](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/repeat-vc03-2/results/repeat-vc03-2/candidate/benchmark/VC03_vus50.json)

The original 8 GiB server-plus-driver run completed the first 19 workloads. During the final FS01 catalog search, the scope reached its memory limit and k6 received SIGTERM after about 2.4 seconds. Its partial 16.95 ms p95 is excluded. On a fresh process at 16 GiB, the unchanged executable completed 211,116 catalog requests at 15.40 ms p95, zero HTTP failures and zero failed checks, against a 26.23 ms target. The raw upstream tool writes a summary on interruption. A completed 30-second interval is required for each reported cell. [Memory observations](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/final-j/residency.jsonl) · [Driver termination](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/final-j/FS01.log)

| Component | Decision | What benefits on the first request |
| --- | --- | --- |
| Edition provider | Keep stable edition-local concept IDs, typed relationship edges and indexed reads for membership, counts, ordered windows and field projection. Read displays and other requested facts for the page in batches. Keep indexed incoming and outgoing graph traversal for property hops. | A novel hierarchy, inline expansion or membership request can use the same primitives as an installed definition. Six independently checked ECL graph cases cover forward, reverse and same-role-group traversal. Full VCL syntax remains open. |
| Definition binding | Bind an installed ValueSet to the actual immutable resource selected in the request view. Keep clause references into that resource. Build a code membership set lazily. Copy definition fields only when the caller requests them. Bind a new inline definition at request time, preserving its contents and the governing edition. | Large explicit lists stop paying to copy a definition, build a membership set and discard the definition on every page. Includes, exclusions, ordering and display overrides remain with the source definition. |
| Text selection | Retain ordered concept IDs for unrestricted native text searches within the immutable edition, keyed by the text, language and activity flag. Bound the storage and let concurrent readers share a ranking in progress. The caller’s ValueSet, page, count, projections and overlays still apply. | The initial search pays for ranking. A different page, count or ValueSet can reuse an eligible edition ranking. A fresh-term workload measures the cost of a miss. |
| Resource catalog and point lookups | Index canonicals to ordered resource references. Borrow selected metadata. Add a bounded cache of encoded successful GET responses for eligible immutable searches and lookups. Qualify reuse by release, mount and complete URI. Bypass reuse for sessions, private context, language headers, diagnostics and external HGVS lookups. | Catalog search and package lookup improve even for previously unseen inputs. The cache separately benefits repeated native lookups. Each router generation owns its entries. |
| Memory and scheduling | Keep the existing worker and session policies. Evaluate the combined server with jemalloc at the 20 GB comparison budget, with 8 GiB as a secondary stress condition. The allocator choice is a deployment setting. | A four-case, five-second screen of the same bulk binary reduced FHIR search from 30.75 to 23.71 ms and listed expansion from 522.17 to 375.59 ms. LOINC lookup and multi-system search still missed target in that screen. |

## What the workload reuses

The catalog stress failure traced to repeated deep copies of resources up to 24 MB each. A separate catalog-only patch keeps references into the immutable catalog, shares large resource encodings across public queries, and emits the requested Bundle in segments under transport backpressure. It completed a fresh 30-second FS01 run at 8 GiB with **12.15 ms p95, 284,425 requests, zero failed checks and a combined peak of 6.18 GiB**. All 1,309 distinct benchmark request bodies plus 76 paging, release, header and isolation controls matched the combined build byte for byte. Adopt this direction for large catalog reads. The experiment has yet to bound the body phase for many slow readers of large private resources. [Streaming design and full-response checks](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/fs-rescue/RESULTS.md) · [Optional patch on top of the measured combined build](../../benchmarks/architecture-catalog-streaming.patch)

On 96 distinct off-generator inputs per operation, a one-client screen of the catalog/lookup prototype reduced first-request p95 from 6.105 to 0.520 ms for catalog search and 1.150 to 0.413 ms for package lookup. First SNOMED lookup went from 0.774 to 0.902 ms and first LOINC lookup from 0.937 to 1.058 ms. Repeating those same native lookups took 0.131 and 0.136 ms respectively. All 1,536 compared responses matched. These figures describe fresh operations on the host’s existing filesystem cache. [Catalog and lookup experiment](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/lookup-catalog/RESULTS.md)

A separate prototype changed the native miss path itself. It prepared a compact encoded fact record for every 128th concept in each of two editions. With HTTP response reuse bypassed, first-lookups of 192 off-generator codes per edition fell from 0.953 to 0.552 ms p95 for SNOMED and from 1.090 to 0.531 ms for LOINC. Reversing deployment order gave 0.816 to 0.606 ms for SNOMED and 0.955 to 0.590 ms for LOINC. Adjacent uncovered codes still used SQLite. All 672 captured responses matched, including different projections. The sampled records occupy 7.14 MiB for SNOMED and 4.20 MiB for LOINC, implying about 1.4 GiB for complete coverage if sizes scale linearly. For deployments dominated by previously unseen codes, prototype a packed, lazily read per-concept fact file behind the same provider interface. The full-scale footprint, first-page faults and 50-client p95 of that extension remain unmeasured. [Native facts experiment](../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5/w8/lookup-catalog/native/RESULTS.md)

For 36 three-edition terms, the text/definition prototype took 40.82 ms at first-use p95 against bulk SQLite’s 38.65 ms. Keeping the term and changing the requested count from 10 to 100 took 1.05 ms against 31.99 ms. First-use p95 for unfiltered listed expansions fell from 56.21 to 12.42 ms and filtered expansions from 103.89 to 55.62 ms. Cases included unchanged totals, different pages, a 2.57 MB response requesting the definition and changing inline content under the same canonical. [Text and definition experiments](../../../.agent-scratch/fhirsmith-next/runs/search-listed-AAYw7e)

Precomputing the edition’s tie-break order as one integer per concept reduces first-use sorting work. Across 228 native searches the two representations returned the identical ordered sequence of 1,267,951 concept IDs. For 15 previously unseen broad short terms, the HTTP p95 fell from 2,566.60 to 2,347.47 ms. The first HTTP screen on a different term mix regressed from 53.90 to 61.47 ms. Keep this index optional for broad first-use search and retain the measured combined build as the default. The experiment’s five-edition activation cost was 10.93 MB and 1.82 seconds. [First-use search and tie ordering](../../../.agent-scratch/fhirsmith-next/runs/search-listed-AAYw7e/RESULTS.md)

## How to coordinate expansion

The general expansion interface should separate **exact membership and count**, **an ordered window**, and **field retrieval**. When complete editions are disjoint by system, the coordinator can skip ranking in later editions once the page is full, while still asking them for exact counts. Overlapping clauses within the same edition need union, subtraction and stable first-include precedence. An open or procedurally defined system still needs a provider that can express incomplete enumeration and preserve its warnings. A local integer ID carries meaning only in the edition that assigned it.

Two experiments exercised this division directly on new inline shapes.

- A source-qualified count-only leaf avoided detailed ranking. Across four broad three-system queries, total client time fell from 2.27 to 1.14 seconds for count zero and from 3.11 to 1.68 seconds for count ten. Offset 1,000 with count 100 fell from 1.99 to 1.26 seconds. All 84 full responses matched, including overlap and language controls. Limiting the first search to a window can make page two expensive because the complete ranking has not yet been retained. Ten second-page requests took 214 ms in total versus 3.4 ms with the preexisting complete rankings. A third variant kept a full ranking on the first nonempty native page while using the cheap exact-count operation for count-only leaves. For 16 broad inputs, p95 was 763 ms against 1,444 ms on the complete-ranking control. For 23 held-out queries, it was 33.47 against 51.00 ms. Ten second-page revisits took 26.2 ms in total, recovering most of the reuse advantage. All 84 full ordered responses matched the control. Advance separate exact-count execution with retained rankings for leaves that actually emit rows. [Window and count experiments](../../../.agent-scratch/fhirsmith-next/runs/search-listed-AAYw7e/window/RESULTS.md)
- An overlap prototype computed union and exclusion using the installed SNOMED edition’s compressed descendant sets. Compared with the combined server, warm count-only p95 dropped from 29.83 to 0.53 ms for a 4,019-member result. A ten-row page fell from 27.67 to 0.60 ms, and a separate 1,278-member result showed the same direction. Full enumeration matched independent recursive SQL on all 5,297 ordered codes and displays across the two fixtures. First process use on the smaller count took 34.64 ms against 15.43 ms on the combined server. This prototype’s narrower loopback endpoint bypasses general FHIR processing. A separate same-runtime comparison held transport, projection, caching and output construction constant. For the larger shape, warm provider p95 fell from 0.874 to 0.032 ms for count-only and from 1.118 to 0.110 ms for a ten-row page. Sixteen fresh server starts showed no consistent first-use gain. Integrate the operator behind a same-edition capability check, then measure it through the complete FHIR path. [Overlapping include and exclude experiments](../../../.agent-scratch/fhirsmith-next/runs/overlap-provider-1ac9/REPORT.md)

## Adjudicating benchmark failures

The timed scripts for three expansion families expect a nonempty result on every request. Both translation scripts expect a successful mapping for every source code. The raw scorecard retains those failures. The following checks answer whether the server returned the appropriate response for the data it actually served.

**Under concurrent load, all 1,008 responses passed independent checks.** A shuffled mix repeated 168 inputs at 50 clients. We timed the HTTP exchanges, then checked each response against the prederived source facts for that input. This mix also exercised the reuse paths. Field-specific coverage includes 68 distinct expansions with 5,443 visible rows, exact totals and offsets, selected typed lookup properties, positive and negative validation decisions, and source and target codes for translations. On the 351-row histamine page, the independent implementation agreed on the identity, display and order of every row. Seven additional R5 catalog probes passed. An offline mutation in each of the 20 families verified that the checker rejected a deliberately wrong HTTP-success response. [Checks under load](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/verified-50/summary.json) · [Coverage and limits of the independent oracle](../../../.agent-scratch/fhirsmith-next/runs/independent-round0-76a2/REPORT.md)

On the same combined build, an exhaustive audit of all 658 translation inputs agreed with the installed maps on the decision, every coded target and its equivalence. All 1,326 entries from the three disputed expansion pools were also issued individually. There was one empty result among 256 hierarchy requests, one among 116 VSAC requests and six among 954 intensional requests. The same inputs had been empty in the earlier audit. This last population-wide check compared emptiness and status. The independent 68-expansion sample checks actual page contents. [Translation source audit](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/disputed-pools/maps/map-audit-summary.json) · [All disputed expansion pools](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/disputed-pools/summary.json)

The checked 50-client mix also shows why the benchmark targets belong to their original workload. With all operation families sharing workers, the Python client observed 20.47 ms p95 for SNOMED lookup, 16.16 ms for LOINC lookup and 67.77 ms for multi-system text. Dedicated upstream generators, different inputs and the k6 client give different latency distributions. There is no published TermBox target for the checked mix. [Mixed request timings and verdicts](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/verified-50)

| Inputs | Source and live evidence | Decision |
| --- | --- | --- |
| EX02 and EX05 empty SNOMED intersections | Source relationship joins found no members for the three predicate pairs. The live R4 endpoint returned zero on all seven disputed request shapes. | Keep exact empty expansions. |
| EX04 VSAC drug list | Our server, pinned FHIRsmith and live tx-dev returned zero for `triptan` and 76 for `sumatriptan`. In the pinned package, none of the terms begins a word with `triptan`. The R4 specification gives servers discretion over filter text interpretation. | Word-prefix matching is consistent with the selected search behavior. Substring search would be a product change. |
| CM01 SNOMED replacements | Six codes have no replacement row in the installed International edition. Live tx-dev returned false on all six. The positive control 225983005 returned 441207001. | Preserve the negative decisions and the edition-specific positive target. |
| CM02 IPS translations | The authored map explicitly marks six entries unmatched. Live tx-dev lacked this IPS map by canonical. Its scope handling also differs on the supplied map. In a controlled request with the original mapping groups, explicit target system and the unresolved scope declarations removed, tx-dev returned six negatives and mapped the positive control `no-known-allergies` to 716186003. | The authored map determines the mapping decisions. The controlled live check supports the group semantics. Exact requests to the two deployments have different map inventories and scope behavior. |
| SS01 opposite ancestry outcomes for the same pair | For 773094000 and 723065009, live tx-dev reported an ancestry relation in International 20250201 and no relation in either direction in 20260701. It could not load the benchmark’s 20260201 edition. | Compare the expected relation using the edition actually requested and served. |

The R4 translation operation distinguishes a target ValueSet (`target`) from a target code system (`targetsystem`). The published request builder sends the target code system URI in `target`. Our existing R4 compatibility behavior interprets a CodeSystem URI as its whole domain if no ValueSet resolves at that URI. Preserve and identify this compatibility behavior when interpreting parity with another deployment. [FHIR R4 translation parameters](https://hl7.org/fhir/R4/conceptmap-operation-translate.html) · [FHIR R4 expansion parameters](https://hl7.org/fhir/R4/valueset-operation-expand.html) · [Source-data audit](TX-BENCHMARK.md#untimed-semantic-checks) · [Request/response records](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN)

Two disagreements with the external server illustrate the value of adjudicating individual answers. On an EX01 page, our index and tx-dev use different stable traversal orders. SQL independently verified the complete membership and reconstructed our requested windows. On EX02, the R4 definition of `generalizes` includes the selected concept itself. Our result included it alongside its six ancestors. Both external implementations omitted it on that request. [Per-input adjudication](../../../.agent-scratch/fhirsmith-next/runs/independent-round0-76a2/REPORT.md) · [FHIR R4 filter operators](https://hl7.org/fhir/R4/codesystem-filter-operator.html)

## Publisher and regression controls

| Serial Publisher replay | Current server, median of 3 | Bulk SQLite, median of 3 | Combined, one run | Full responses matching current |
| --- | ---: | ---: | ---: | ---: |
| 16 development builds | 5.20 ms | 5.27 ms | 4.57 ms | 3,740 / 3,740 |
| Four held-out builds | 13.36 ms | 13.93 ms | 11.33 ms | 208 / 208 |

These are local p95s. No published TermBox timings exist for these exact Publisher traces. Comparisons retained the original request order, client-selected page sizes and session sequencing. All 3,948 normalized responses, statuses and historical comparison verdicts matched the current server. Earlier differences from historical Publisher references remain recorded. The combined build’s R4-only development p95 was 4.59 ms, above the proposed 2 ms local target. [Per-workload timings](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/publisher-stats.json) · [Historical R4 and R5 adjudications](PUBLISHER-ADJUDICATION.md)

The fixed development and held-out streams made 284 HTTP calls with zero status or normalized full-response differences. The held-out cases included six relationally checked multi-hop queries and inline definitions, private language supplements, imports, exclusions, edition switches and exact counts. All 139 Rust library, binary and integration tests passed, including the 28 data-dependent tests rerun with pinned local editions and supplements. [Fixture results and Rust test logs](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN)

## Reproduction

The historical prototype patch applies to the original experiment base. Its 15 files have since been integrated into the working tree. Build the current server with `cargo build --release --locked --offline`. The measured configuration preloaded `/usr/lib/libjemalloc.so.2` in the server process only. The complete benchmark used executable SHA-256 `46ebd99411d40df69ebf84a9215c008223c9fd9798fca862b610ce63ab4a0d95`. The run directory contains the ordinary R4/R5 manifests, pinned upstream runner inputs, server launcher and comparison ledger or links to them. [Prototype patch](../../benchmarks/architecture-candidate.patch) · [HTTP benchmark runner](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/bench.py) · [Independent correctness runner](../../../.agent-scratch/fhirsmith-next/runs/independent-round0-76a2/REPORT.md#run)
