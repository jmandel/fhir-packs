# Executing unseen compound terminology queries

Four prototypes use indexes over terminology facts to answer new inline expressions. A caller can change the roots, list, filters, order, offset or count on every request. We measured the work required for those expressions, the frequency with which real workloads used each operator and the resulting end-to-end tail.

**Decision.** Take ordered set composition and selective relationship traversal forward independently. Both made fresh, expensive expressions cheaper. Scoped single-word search also improved a published constrained-text workload on two runs, while repeated pages favored an existing global ranking. Both Rust builds beat all 20 published p95 targets on the repeated Round 0 pools with application caches enabled. First-use performance needs a separate comparison. For Publisher, prioritize language-aware page projection across providers and binding inline definitions for individual or batched validation. The branch census and reversed replay provide no evidence of an overall Publisher gain from these four prototypes. [Publisher tail and proposed experiments](#what-changed-across-the-ig-collection)

## All 20 published TermBox targets

The Rust baseline finished below the published TermBox p95 in **20/20** families. The combined Rust prototype finished below it in **20/20**. The baseline served 6,817,869 requests and the prototype 6,939,093. Both passed all 20 preflights and had zero k6 HTTP failures. On the same host the prototype had a lower p95 than baseline in 11/20 families. Only three families reached changed operators, so the other 17 act as controls.

**Cache sensitivity.** The authors draw from randomized finite pools to avoid repeatedly hitting one code. Eligible positive public GETs in FS01 and LK01–LK04 can return an encoded response before the terminology worker runs. The pools contain 1,309, 2,000, 2,000, 279 and 2,000 distinct requests respectively. The response store has up to 8,192 keys across 16 shards, with byte and per-response limits. EX03 and EX07 can reuse a complete edition-specific ranking across page sizes for their 141 and 765 distinct terms. EX04 can reuse membership for the ten installed definitions and the matching ordinals for repeated filters. These eight rows measure a mixture of underlying computation and reuse. The original timed run did not record hit rates or hit/miss p95. The other twelve rows have not been certified free of query-dependent reuse. [Benchmark methodology](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/site/src/pages/methodology.mdx#tests) · [HTTP cache](../../src/http/encoded.rs) · [Ranked search cache](../../src/edition/ranked_cache.rs)

**Same-binary LK01 check.** With the original 2,000 SNOMED lookup URLs primed and 50 clients, eight-second runs with normal HTTP reuse measured **5.53 and 5.59 ms p95**. Bypassing just the encoded response layer measured **16.42 and 15.58 ms**. Both normal runs were below the **13.69 ms** published TermBox target and both bypass runs were above it. The bypass used a constant cookie, which this server checks only for HTTP cache eligibility. The order was normal, bypass, bypass, normal. Each URL returned byte-identical successful responses in both modes. This short control isolates one reuse layer on a warm working set. First-ever code lookups and TermBox cache-disabled p95 remain unmeasured in this comparison. [Measured cells](../../benchmarks/lk01-response-cache.json) · [Runner and logs](../../../.agent-scratch/fhirsmith-next/runs/tx058-cache-ablation-E1eR6f)

For architecture selection, measure new codes, terms and ValueSet definitions with edition indexes and filesystem pages warm. Replay the same workload with query-result caches bypassed, and report hit rate, hit p95, miss p95 and overall p95 with reuse enabled. Bypass encoded HTTP responses, term rankings and filtered result lists independently. Keep the authored ValueSet's membership index as a separate experimental factor, and verify ordered responses in each arm. A one-client off-pool experiment already separated two effects. First SNOMED lookup p95 went from 0.774 to 0.902 ms on the catalog/lookup prototype. Repeating it took 0.131 ms. First catalog searches improved from 6.105 to 0.520 ms. The published TermBox table supplies a target only for the authors' traffic mix. [Prior off-pool comparisons](ARCHITECTURE-DECISION.md#what-the-workload-reuses)

Each row is a separate 30-second workload with 50 clients. The three timing columns are p95 in milliseconds, and lower is faster. The last column compares the prototype directly with the published TermBox target. The incidence column counts distinct requests in a complete replay.

| Case | Query pattern | Changed / distinct | Rust baseline | Rust prototype | Published TermBox | Lower p95 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| FS01 | ValueSet and CodeSystem search | 0 / 1,309 | 25.73 | 20.64 | 26.23 | Rust prototype |
| LK01 | SNOMED lookup | 0 / 2,000 | 5.07 | 5.15 | 13.69 | Rust prototype |
| LK02 | LOINC lookup | 0 / 2,000 | 6.35 | 6.41 | 14.30 | Rust prototype |
| LK03 | Package CodeSystem lookup | 0 / 279 | 3.52 | 3.59 | 15.76 | Rust prototype |
| LK04 | RxNorm lookup | 0 / 2,000 | 3.77 | 3.83 | 12.07 | Rust prototype |
| LK05 | Unknown SNOMED lookup | 0 / 2,000 | 4.76 | 4.67 | 13.53 | Rust prototype |
| VC01 | SNOMED implicit ValueSet validation | 0 / 2,000 | 10.07 | 9.90 | 14.19 | Rust prototype |
| VC02 | SNOMED code and display | 0 / 2,000 | 10.25 | 10.35 | 13.50 | Rust prototype |
| VC03 | SNOMED hierarchy membership | 0 / 1,831 | 13.12 | 11.17 | 13.56 | Rust prototype |
| EX01 | SNOMED implicit paged expansion | 0 / 6,576 | 40.28 | 40.05 | 274.71 | Rust prototype |
| EX02 | SNOMED hierarchy filters | 15 / 256 | 21.31 | 14.95 | 81.71 | Rust prototype |
| EX03 | SNOMED text search | 0 / 282 | 11.22 | 11.56 | 436.59 | Rust prototype |
| EX04 | VSAC expansion | 0 / 116 | 28.78 | 29.96 | 422.67 | Rust prototype |
| EX05 | Intensional SNOMED expansion | 20 / 954 | 17.00 | 14.78 | 62.41 | Rust prototype |
| EX06 | Intensional RxNorm expansion | 0 / 39 | 25.36 | 26.51 | 92.06 | Rust prototype |
| EX07 | Multi-system text expansion | 0 / 1,702 | 43.00 | 45.36 | 114.04 | Rust prototype |
| EX08 | Combined SNOMED filters | 1,920 / 1,920 | 29.01 | 23.92 | 57.52 | Rust prototype |
| SS01 | SNOMED subsumption | 0 / 775 | 5.91 | 5.73 | 10.86 | Rust prototype |
| CM01 | SNOMED replacement translation | 0 / 228 | 5.06 | 5.02 | 9.80 | Rust prototype |
| CM02 | Package ConceptMap translation | 0 / 430 | 3.92 | 3.88 | 9.67 | Rust prototype |

Same-hardware Rust measurements used a Ryzen 5 3600, four physical cores/eight logical CPUs shared by k6 and the server, jemalloc for Rust, and a decimal 20 GB cgroup allowance. The maximum observed cgroup peaks were 10.81 GB and 9.36 GB respectively. Published TermBox used an Apple M3 with eight cores and a 20 GB Docker allowance. Clinical editions differ. Raw upstream assertions failed on some requests in five families, as expected for the 20 edition-backed negative inputs described below. The scorecard preserves those checks, p50, p95, p99 and throughput. [Published TermBox data](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/site/src/data/round-0.json) · [Machine-readable workload scorecard](../../benchmarks/compound/workloads.json)

Three focused repeats used fresh server processes, with the prototype run before baseline. Each retained the same 50 clients, 30 seconds and upstream parameters.

| Case | Repeat Rust baseline p95 | Repeat Rust prototype p95 | Published TermBox p95 |
| --- | ---: | ---: | ---: |
| FS01 | 21.67 | 21.72 | 26.23 |
| VC03 | 11.03 | 11.09 | 13.56 |
| EX08 | 30.84 | 22.34 | 57.52 |

## Coverage of the two workloads

The combined candidate produced the same HTTP status and complete normalized ordered answer as the Rust baseline for all **28,697 distinct Round 0 wire requests**. An instrumented copy with per-request operator markers produced the same 28,697 answers. The uninstrumented binaries supplied the latency measurements. The enumeration preserves upstream request construction, pool multiplicities and both random page sizes in EX03. Local response origins and generated expansion UUIDs and timestamps are normalized. Array order, total, offsets, IDs, designations and other fields are retained. [Pinned upstream workload](https://github.com/HealthSamurai/tx-benchmark/tree/78bdffa769e21ac5d654f5dad412d1becf9d7e57/k6) · [Reproduce the enumeration](../../tools/enumerate_round0_requests.mjs)

| Round 0 family | Distinct requests using a prototype | What actually executed |
| --- | ---: | --- |
| EX02 · SNOMED hierarchy filters | 15 / 256 (5.9%) | Ordered hierarchy union or exclusion |
| EX05 · Intensional SNOMED expansion | 20 / 954 (2.1%) | Ordered hierarchy union or exclusion |
| EX08 · Combined SNOMED filters | 1,920 / 1,920 (100%) | All reached bounded ranked windows. 1,800 also restricted SNOMED single-word candidates. |
| Other 17 families combined | 0 / 25,567 | Includes all 1,702 EX07 multi-system text requests, 282 EX03 SNOMED text requests and every successful and unsuccessful lookup. |

EX07 searches unrestricted systems. Its 1,702 requests use two or three of SNOMED, LOINC and RxNorm, so each edition already has direct access to the global ranking. EX08 combines an is-a hierarchy, a coded property and a word or phrase in one SNOMED include. Its 640 selections each ask for 10, 25 and 50 rows. The 120 two-word requests use the bounded window alone. No EX08 request asks for count zero. The upstream timing checks accept a nonempty page, while our differential checks also compare the total and every ordered row. [EX07 request builder](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/k6/EX/EX07.js) · [EX08 request builder](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/k6/EX/EX08.js)

Each of the 20 families is a separate sustained 50-client benchmark with its own p95. There is no published cross-family traffic mix. Counting distinct input strings across families cannot determine a production p95. For Publisher the original mixture is known. The full collection comprises 20 builds, 3,948 executed requests, 207 matching skips and retained per-client sessions. Across six independent Publisher captures, all 3,948 HTTP statuses and bodies matched the baseline after normalizing the server address, issued cache IDs, generated expansion metadata and timing diagnostics, with array order retained. No Publisher call reached any of the four new physical operators. Its timings are therefore a control for run-to-run effects on the existing paths.

### What happened inside the three affected Round 0 families?

This check ran the actual upstream requests serially on two fresh pairs of processes in opposite orders. Every affected hierarchy expression was included. Text samples were seeded separately for the two forms. “First” is the first cycle in a fresh process. A second cycle immediately repeated the same requests. Values are wall-clock p95 in milliseconds, so compare each baseline and prototype horizontally. The 50-client family scorecard uses the original traffic mix.

| Actual published subset | Distinct inputs | First baseline | First prototype | Repeat baseline | Repeat prototype |
| --- | ---: | ---: | ---: | ---: | ---: |
| EX02 · Ordered union or exclusion | 15 | 34.27 | **0.64** | 33.01 | **0.67** |
| EX05 · Ordered union or exclusion | 20 | 17.18 | **0.65** | 17.19 | **0.56** |
| EX08 · Scoped single word | 48 sampled of 1,800 | 4.48 | **3.22** | 3.94 | **1.32** |
| EX08 · Two-word bounded window | 48 sampled of 120 | 26.31 | 25.35 | 23.46 | 23.74 |
| EX02 · Existing paths, control | 18 sampled of 241 | 6.31 | 6.91 | 4.63 | 4.56 |
| EX05 · Existing paths, control | 18 sampled of 934 | 7.79 | 8.65 | 0.99 | 0.97 |

Under sustained 50-client load, full-family EX02 improved from 21.31 to 14.95 ms and EX05 from 17.00 to 14.78 ms. EX08 improved from 29.01 to 23.92 ms and again from 30.84 to 22.34 ms on a fresh-process repeat. Its gain provides evidence for scoped single-word page execution on this mix. Unrestricted EX07 measured 43.00 ms baseline, 45.36 ms prototype and 114.04 ms on published TermBox, with zero new-operator hits.

Of the real EX08 requests, 6.25% contain two words. That subset was much slower than single-word search in the stratified sample and benefited little from selecting the final window. To investigate its effect on family p95, record per-request rank work under load and test intersecting multiword postings before detailed scoring. Preserve the edition-wide ranking rules, ordered page, language and exact total. [Finite workload shapes](../../benchmarks/compound/text/round0-shapes.json)

## What changed across the IG collection?

Zero of the 3,948 executed calls used a new operator. The first pooled p95 improved by 2.03 ms. In the reverse-order comparison the prototype was 0.24 ms slower. The held-out cohort was slower on the prototype in both pooled comparisons. The direction varies by release in the reverse-order run. These are client wall-clock measurements of local Rust servers. Published TermBox data do not include this collection.

| Cohort | Executed | Baseline first pair | Prototype first pair | Baseline reverse pair | Prototype reverse pair |
| --- | ---: | ---: | ---: | ---: | ---: |
| **All builds pooled** | **3,948** | **6.37** | **4.34** | **4.45** | **4.69** |
| Development, both releases | 3,740 | 6.01 | 3.87 | 3.87 | 3.95 |
| Development R4 | 3,534 | 6.05 | 3.88 | 3.85 | 3.90 |
| Development R5 | 206 | 5.17 | 3.51 | 6.69 | 4.80 |
| Held-out, both releases | 208 | 12.05 | 13.39 | 12.12 | 12.73 |
| Held-out R4 | 71 | 13.41 | 17.47 | 16.66 | 14.58 |
| Held-out R5 | 137 | 8.82 | 9.59 | 8.98 | 8.40 |

All entries are request-weighted p95 in milliseconds within the indicated cohort. The pair on the right ran the prototype first. All 3,948 ordered answers matched the current Rust engine, as did the 207 harness skips. Against maintained FHIRsmith, 3,457 of 3,948 executed answers matched strictly; the other 491 differ and were unchanged since they were labelled (a hash check, not agreement). Current counts are in [STATUS.md](../../STATUS.md). [Publisher case-level findings](IMPLEMENTATION-PLAN.md#ig-publisher-findings)

**What would move this p95?** In development R4, 144 of the same 177 requests made the slowest 5% on both runs of the baseline. The original tail contained 83 expansions, 54 individual ValueSet validations and ten batch validations. Its expansions accounted for 4.05 seconds of the tail's 5.81 seconds. All 223 expansion requests asked for 1,000 rows. Forty of 42 filtered expansions and all 24 responses that filled 1,000 rows reached the tail. Twenty-nine of the slow filtered expansions used ISO country-code regex and 11 used SNOMED hierarchies. None supplied an operation-level text search.

The 62 successful tail expansions that returned at least 100 rows covered five systems and consumed 3.78 seconds. Forty-seven requested flat output without properties or designations. Language selection still matters. Today's bulk native page projection has language, layer and system restrictions. The next expansion experiment should carry ordered concept IDs from selection through page construction and resolve only the requested, language-correct display and fields in a batch. Include the generic and procedural providers as well as native editions. Time predicate evaluation, provider hydration and response writing independently. Replay these actual requests, preserve totals, ordering, error cases, languages and the caller's page size, and compare both orders on the full IG collection.

The individual and batch validation calls need their own experiment. Fifty of the 54 slow individual validations carried an inline ValueSet, and 13 included uploaded resources. The ten slow batches contained 1,371 codings. Measure parsing and binding of the inline definition and session overlays separately from point or batch membership. Compare binding once per request and probing grouped codes by edition against the current path. A simple sensitivity analysis illustrates the opportunity. Halving the recorded expansion wall times alone would move pooled p95 from 6.37 to 5.77 ms in the first baseline and 4.45 to 3.99 in the second. Halving validation and batch wall times alone gives 4.68 and 3.41 ms. Halving both gives 4.02 and 2.73 ms. Those are hypothetical recomputations with all other calls fixed. [Tail analysis, including the held-out builds](../../benchmarks/compound/publisher-tail/REPORT.md) · [Request shapes and denominators](../../benchmarks/compound/publisher-tail/counts.json)

## Which architecture choices earned their complexity?

| Decision | Evidence from unseen expressions | Where the evidence stops |
| --- | --- | --- |
| Use an authored concept list as the driver when other clauses are indexed membership predicates. Resolve its codes in a batch and probe the edition's compressed descendant sets. | For a 257-code list against 124,411 descendants at 50 clients, first-use p95 fell from 1,858 to 42 ms. Reversing build order gave 1,804 to 39 ms. A 4,096-code list with an import containing its own exclusion fell from 1,304 to 52 ms on R4 and 1,309 to 32 ms on R5. | The 128-code control was slower in three of five waves. Even byte-identical builds differed by up to 5.32 ms. Keep a short-list control at integration. The new large-list and multiple-import operators were never needed in the Round 0 inputs. [Set experiments](../../benchmarks/compound/sets/TX055-SETS.md) |
| Count and page a union of ordered hierarchy postings. Mark excluded and previously emitted concept IDs in a per-query bitset. Read code and display only for rows in the page. | On the first observation of each anonymous expression, p95 fell from 23.60 to 3.72 ms for exact counts, 16.21 to 0.91 ms for ten-row first pages and 25.02 to 4.44 ms for deep offsets. All 202 requests and 1,616 observations agreed with independently reconstructed answers. | Native same-edition inclusive and strict-descendant clauses with authored order. Point validation kept its existing path. Only 35 published requests had this shape. [First-use distributions](../../benchmarks/compound/hierarchy/first.json) · Independent hierarchy runner: `git show 6920050:tools/benchmark_compound_hierarchies.py` (read v5 edition tables; removed) |
| Let typed relationship traversal start from either end. Probe outgoing edges when the source is small and the target is broad. Retain incoming postings for narrow targets. | For a large hierarchy target, first-use HTTP p95 at 50 clients fell from 795 to 203 ms. This replicated on the corrected binaries, 769 to 200 ms. Nested two-hop p95 initially fell from 23.84 to 15.01 ms. After the correctness repair it rose from 21.39 to 22.93 ms, while median fell from 18.69 to 11.01 ms. The source-checked experiment compared forward, reverse and meet-in-the-middle plans. | The guard matters. With 32 high-degree sources and 33–34 mostly singleton targets, unconditional forward traversal regressed 11.69 to 14.41 ms. Keep the current group, inverse and literal paths. Meet-in-the-middle won a balanced two-hop case at provider level and still needs an HTTP implementation. [Graph experiment](../../benchmarks/compound/graph/RESULTS.md) · [Post-repair comparison](../../benchmarks/compound/graph/repair-abba.json) |
| Separate exact count, text ranking and page projection. Keep the edition-wide lexical cutoff when computing an ordered SNOMED page. | Across 23 previously unseen exact counts, median fell from 2.80 to 1.00 ms. First-use p95 went from 148.46 to 156.02 ms with cold language discovery. Repeated count p95 fell from 7.61 to 2.97 ms. A cached edition-wide ranking gave the best immediate second-page p95, 2.64 ms against 8.87 baseline and 10.86 scoped. | The complete EX08 workload also supports scoped single-word pages on a structural restriction. An experiment with ranking reuse across differing scopes should include fresh and repeated terms. Page latency depends on scope, term and request order. All 115 acceptance cases, 414 timed comparisons and 12,722 ordered identities matched. [Text measurements](../../benchmarks/compound/text/aggregate.json) · [Reference and controls](../../benchmarks/compound/text/README.md) |

The representation decision depends on which operands already exist. For fresh authored lists, probing a borrowed Roaring hierarchy posting beat building both bitmaps and intersecting them in **70 of 70** list-size/selectivity cells. When both inputs were prepared, Roaring won exact counts in **67 of 70**. For two-hop graphs, one source and 129 targets touched two edges forward and 11,846 backward. With 1,145 sources and one target, reverse touched 26 edges against 1,662 forward. Eight selective sources and eight selective targets sharing a middle property touched 32 edges meeting in the middle, compared with 2,907 and 7,707 from one side. A useful execution interface exposes membership probes, ordered enumeration, typed incoming and outgoing neighbors, and the cost of constructing each representation. Immutable indexes support that interface for newly supplied definitions. [Set measurements](../../benchmarks/compound/sets/tx055-sets.json) · [Graph measurements](../../benchmarks/compound/graph/aggregate.json)

## Correctness independent of the baseline

The five historically disputed Round 0 pools contributed 1,984 distinct inputs. All passed the existing edition-bound scorer on the combined candidate, including 20 valid negative answers. A different 168-input sample across all 20 families passed all 1,008 source-checked HTTP responses at 50 clients. On the official core suite, both releases kept the same verdict and diagnostic on all 1,516 occurrences and the same ordered fields on all 1,572 paired HTTP responses per release. Each passed 1,475, failed 26, reported 13 errors and skipped two. The full differential proves preservation. The independent checks and the existing case reviews establish what was actually adjudicated. [Published-input scoring](TX-BENCHMARK.md#source-bound-adjudication) · [Core suite case reviews](IMPLEMENTATION-PLAN.md#core-terminology-correctness)

Graph controls found a genuine error on two ungrouped equality queries. The numeric drug strength 2 was being interpreted as a concept with internal ID 2. Direct edition facts, the classic FHIRsmith worker and ten version-pinned tx-dev requests distinguish this false positive from a valid numeric match. The FHIRsmith SQLite worker shared the collision. Rust commit `1f34d5c` checks the operand type and carries a self-contained regression. The independent fix-only release corrected both wrong answers, matched all ten reference cases and preserved all 28,697 Round 0 and 3,948 IG answers. The original performance comparison used both binaries from before this repair. [Regression and repair](../../src/edition/ecl/refine.rs) · [Reference cases](../../benchmarks/compound/graph/compatibility/tx-dev.json)

The timed baseline executable is `2644ba807a30` and the four-operator candidate is `b7adcc4fc011`. The exact experiment patch on source `64d98f7` lives in commit `f38ce49`. The current patch applies over the correctness repair. Clinical files, response bodies, private database indexes and executables live outside Git. [Combined prototype source](../../benchmarks/compound-execution.patch) · [Complete local run](../../../.agent-scratch/fhirsmith-next/runs/tx055-integration)

## Reproduce or assign a workstream

1. Use a clean checkout of Rust revision `64d98f7` and the patch from commit `f38ce49` to rebuild the exact timed source. Use the current experimental patch with main if the typed-value fix is required. Build with the same release profile, toolchain and allocator. The four prototypes can be evaluated independently using the linked set, graph, hierarchy and text runners.
2. Check out `HealthSamurai/tx-benchmark` at `78bdffa769e21ac5d654f5dad412d1becf9d7e57`. Run `node tools/enumerate_round0_requests.mjs <upstream> > requests.ndjson`. The expected SHA-256 of that file is `7c5d312ecf50934509daa479c601668d6d1301996e3cb29aaba2f87b4eb42343`. Start each server with the same clinical manifest, then run `python tools/capture_round0_answers.py requests.ndjson <r4-root> answers.ndjson` using a separate output for each build. Compare status and digest by request ID.
3. For branch attribution, apply the diagnostic patch on top of the four-operator source and replay the two full workloads with request IDs. A marker is emitted only after an operator is reached. Verify complete answer equivalence between the instrumented and timed builds. Use the uninstrumented release for k6. [Diagnostic patch](../../benchmarks/compound/trace-execution.patch) · [Publisher runner and comparator](../../tools/architecture_fixtures.py)
4. Run all 20 unmodified upstream k6 families at 50 clients for 30 seconds each, after the upstream preflight and warmup. Replay the 20 real IG builds serially within their established sessions on both deployment orders. Preserve failures and skips. Report the Round 0 families separately against their own targets and compute the IG quantiles from individual executed calls.
