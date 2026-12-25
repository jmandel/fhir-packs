# VSAC, terminology correctness and performance

The [overall architecture agenda](../../AGENDA.md#one-search-index) proposes one designation-level FTS5 index and a shared selection engine for native editions, FHIR packages and private resources. Current VSAC definitions enter via the standalone API adapter. The agenda tracks package-ingestion work, mixed-load picker latency and request-local validation costs, with separate results for Round 0, Publisher, EHR, agent and backend traffic. [Interactive measurements](../../benchmarks/workloads/interactive-baseline.md)

This is the working implementation log. The unit of comparison is one request on identified ValueSet and CodeSystem versions. The goal is to serve correct answers on the HL7 terminology tests and real IG Publisher traffic, then lower p95 against the published TermBox targets while preserving those answers. [Issue tracker](workplan/WORKPLAN.md) · [Architecture experiments](ARCHITECTURE-EXPERIMENTS.md) · [Raw runs](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration)

| Work | Status | Evidence or next decision |
| --- | --- | --- |
| Git checkpoint and executable | Committed | The original implementation is in `f1dba29`. The selected catalog implementation is in `ec3b76f`, release binary SHA-256 `2644ba807a30053b8a2fc7f642c0b315cc1b78125a5a6dfbb27314e2bea0380a`. |
| Standalone VSAC importer | Verified | Authenticated NLM returned 54 versions for ten canonicals. Their compositions matched the FHIRsmith mirror. The separate mirror import produced 40,267 versions across 18,176 canonicals. Current and historical CommonLOINCLabCodes pass R4/R5 serving checks. |
| Round 0 correctness | Verified on the selected executable | All 1,984 source-adjudicated inputs in the five disputed families pass, including 20 valid negative answers. All 1,008 responses in a separate, 168-input mixed replay covering all 20 families passed at 50 clients. [Source scorer](TX-BENCHMARK.md#source-bound-adjudication) |
| HL7 core terminology tests | Verified on R4 and R5 | Each release passed 1,475 of the 1,516 case occurrences selected, which are 39 of the 47 published suites without their translate cases; the published manifest has 1,806 cases and the full run is in [STATUS.md](../../STATUS.md). A local FHIRsmith deployment on the same data passed 1,474 (R4) and 1,473 (R5) of the same list, and Rust passed each of those; this compares with a local deployment, not with tx.fhir.org. The selected catalog index preserved all 3,144 paired HTTP responses from the repaired Rust build. [Case breakdown](#core-terminology-correctness) |
| IG Publisher traffic | 491 of 3,948 answers differ from FHIRsmith | 3,457/3,948 executed calls match maintained FHIRsmith strictly. The other 491 differ; each is unchanged since it was labelled by a script (a hash check on the transcript and both answers, not agreement). Under the current rule every difference from the current JS server counts as ours-wrong; current counts are in [STATUS.md](../../STATUS.md). The two newly identified Rust defects are repaired. The selected catalog index left all 3,948 Rust answers and 207 harness skips identical to the previous Rust build (a regression statement). [Case-by-case findings](#ig-publisher-findings) |
| Round 0 and Publisher performance | Final measurements recorded | Rust p95 was below published TermBox p95 in 20/20 families at 50 clients. Held-out R5 Publisher median-run p95 increased from 6.49 to 7.06 ms in three controlled pairs. [All 20 targets](#round-0-scorecard) · [Publisher distributions](#publisher-performance) |

## Priority experiments for hard terminology queries

We tested four ways to execute a previously unseen ValueSet against an installed edition. The combined candidate preserved the ordered answers to every distinct published Round 0 request and every executed IG request. Both Rust builds beat all 20 published TermBox p95 targets on the repeated input pools with application caches enabled. Only EX02, EX05 and EX08 exercised the new code and all three improved. None of the 3,948 Publisher calls reached it. [Decisions, distributions and workload coverage](COMPOUND-QUERY-EXPERIMENTS.md)

| Workstream | Decision and experiment to assign |
| --- | --- |
| Ordered set composition | Take the ordered hierarchy union/exclusion and the candidate-driven explicit list through independent integration. Selections should retain edition IDs until a page needs display and code, and support both new inline and installed definitions. Keep point validation, short-list controls and full ordered-answer comparisons. The existing primitives produced large first-use wins on real and generated queries. |
| Typed traversal | Integrate the guarded choice between incoming and outgoing concept edges independently. Verify the fixed concrete/concept discriminator, grouped and inverse selection on the intended graph shapes. The broad-target 50-client p95 reduction survived the repair. Nested two-hop median improved while the p95 benefit did not replicate. Keep meet-in-the-middle as a provider experiment. |
| Restricted search | Keep counting separate from ranking. Retest scoped single-word pages at 50 clients on EX08, and compare multiword candidate intersection ahead of exact scoring. Reusing a global ranking won on repeated pages. Unrestricted multi-system EX07 uses the existing ranked index. |
| Publisher expansions and validation | Profile and test language-aware ordered page projection across native, generic and procedural systems, with page size and fields taken straight from the transcripts. Separately measure the cost of binding inline ValueSets and session resources for individual and batched point validation. The held-out R5 run has its own tail mix. [Source shapes and per-operation controls](../../benchmarks/compound/publisher-tail/REPORT.md) |

## Round 0 scorecard

**With application caches enabled, Rust finished below the published TermBox p95 in 20 of 20 cases on the repeated upstream pools.** First-use performance is tracked separately in TX-058. Five rows can reuse an encoded response and three more can reuse search or expansion results. [Cache sensitivity and independent controls](COMPOUND-QUERY-EXPERIMENTS.md#all-20-published-termbox-targets) Each row is a separate 30-second run with 50 concurrent clients on the same warmed Rust server. The upstream requests select the response content, page size and offset. Columns retain the workload's actual distribution, including negative answers. The cells total 6,866,661 requests, with zero k6 HTTP failures. All 20 upstream preflights passed.

Rust ran natively on a Ryzen 5 3600 with the server and k6 sharing eight logical CPUs (four physical cores), jemalloc for the server and a 20 GB combined memory allowance. The sampled cgroup peak was 11.17 GB. Published TermBox ran on an eight-core Apple M3 with Docker allocated 20 GB. The clinical editions differ. These are cross-host p95 targets for Round 0 at 50 clients. The machine-readable table includes both servers’ p50, p95, p99 and throughput. [Published data](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/site/src/data/round-0.json) · [Selected run data, raw checks and fingerprints](../../benchmarks/round0-selected.json)

| Case | Query pattern | Rust p50 ms | Rust p95 ms | TermBox p95 ms | Rust p99 ms | Lower p95 | Failed k6 checks |
| --- | --- | ---: | ---: | ---: | ---: | --- | ---: |
| FS01 | ValueSet and CodeSystem search | 5.39 | **24.38** | 26.23 | 41.63 | Rust | 0 |
| LK01 | SNOMED lookup | 1.60 | **5.09** | 13.69 | 8.73 | Rust | 0 |
| LK02 | LOINC lookup | 1.85 | **6.29** | 14.30 | 11.06 | Rust | 0 |
| LK03 | Package CodeSystem lookup | 1.22 | **3.47** | 15.76 | 5.36 | Rust | 0 |
| LK04 | RxNorm lookup | 1.28 | **3.83** | 12.07 | 6.03 | Rust | 0 |
| LK05 | Unknown SNOMED lookup | 2.21 | **4.77** | 13.53 | 10.61 | Rust | 0 |
| VC01 | SNOMED implicit ValueSet validation | 6.14 | **10.01** | 14.19 | 15.55 | Rust | 0 |
| VC02 | SNOMED code and display | 6.26 | **10.51** | 13.50 | 15.09 | Rust | 0 |
| VC03 | SNOMED hierarchy membership | 7.21 | **11.04** | 13.56 | 15.69 | Rust | 0 |
| EX01 | SNOMED implicit paged expansion | 27.80 | **39.59** | 274.71 | 44.71 | Rust | 0 |
| EX02 | SNOMED hierarchy filters | 11.63 | **21.83** | 81.71 | 34.00 | Rust | 429 |
| EX03 | SNOMED text search | 7.47 | **11.54** | 436.59 | 15.52 | Rust | 0 |
| EX04 | VSAC expansion | 18.96 | **28.67** | 422.67 | 35.15 | Rust | 640 |
| EX05 | Intensional SNOMED expansion | 9.87 | **16.71** | 62.41 | 24.38 | Rust | 857 |
| EX06 | Intensional RxNorm expansion | 12.95 | **25.87** | 92.06 | 34.85 | Rust | 0 |
| EX07 | Multi-system text expansion | 30.99 | **42.37** | 114.04 | 79.28 | Rust | 0 |
| EX08 | Combined SNOMED filters | 21.42 | **30.08** | 57.52 | 46.19 | Rust | 0 |
| SS01 | SNOMED subsumption | 3.08 | **5.69** | 10.86 | 10.78 | Rust | 0 |
| CM01 | SNOMED replacement translation | 2.33 | **4.92** | 9.80 | 9.64 | Rust | 14,118 |
| CM02 | Package ConceptMap translation | 1.42 | **3.83** | 9.67 | 5.62 | Rust | 11,324 |

The upstream random checks recorded 27,368 assertion failures across five workload families. In the independent, deterministic replay on the same executable, all 1,984 inputs in those families passed the source checks. Twenty distinct inputs legitimately return an empty page, an empty match or a negative decision. Sampling those inputs repeatedly explains how the timed assertion count can be large. A separate mixed-family run checked all 1,008 captured responses from 168 distinct inputs at 50 clients. The timed k6 run records assertions and durations; semantic verification uses the captured replays. [Per-family and per-input scoring](TX-BENCHMARK.md#source-bound-adjudication) · [Mixed-workload evidence](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/verified-selected)

The preceding corrected search build also finished below all 20 TermBox p95 targets. Its multi-system search took 43.00 ms against 114.04 ms, and its successful SNOMED lookup took 5.16 ms against 13.69 ms. The scores above use the release with the catalog change and both Publisher bug fixes. [Earlier corrected run](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/published.log) · [Within-family workload analysis and original engine distributions](TAIL-LATENCY.md)

A fresh-process repeat measured FS01 at **22.37 ms** (published TermBox 26.23 ms) and VC03 at **11.11 ms** (published TermBox 13.56 ms). Both repeats used the same 50 clients, 30-second interval, CPU affinity and memory limit. [Repeat cells](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/selected-margin/results/selected-margin/candidate/benchmark)

## Decisions and changes of plan

- **Scoring.** A blanket allowance for an empty page or negative map would have hidden errors. The portable scorer verifies the pinned inputs, exact source-derived expectations and the tested executable. It retains the upstream assertions and fails mutations. Fifteen other families have a separate independent sample.
- **Search.** Native, generic and supplement providers use shared matching rules over their own indexes. Leading-zero SNOMED searches return only genuine name matches. Explicitly listed SNOMED concepts use authored terms and the provider's significant names in the requested language. Explicitly listed inactive rows are eligible unless the request excludes them. Whole-system searches keep their wider description scope. The complete filtered SNOMED list reconstruction found 563 invalid extra matches and 276 missing retired matches across request/code pairs in the previous build.
- **Reuse.** A correct explicit-list search initially took 519.48 ms p95 in the seven-second EX04 screen. Retaining eight active definitions yielded 438.76 ms. Ten definitions participate in the workload. A bounded cache of eligible edition-bound matching ordinals yielded 31.46 ms. Counts, offsets, flags, private overlays and inline definitions remain request-scoped. The final decision uses the longer workload measurements.
- **VSAC data source.** Round 0 pins `us.nlm.vsac#0.24.0` for both Rust and FHIRsmith. Production FHIRsmith uses an authenticated NLM sync and local SQLite mirror. The mirror's last recorded successful sync was June 22, 2026. Four of ten EX04 canonicals have newer business versions in that mirror than in the benchmark package. The engine defects above reproduced on *identical* inputs. A newer dataset gets a separate comparison. [Package release and deprecation](https://www.fhir.org/packages/us.nlm.vsac/) · [Benchmark configuration](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/servers/fhirsmith/library.yml#L16) · [NLM FHIR API](https://www.nlm.nih.gov/vsac/support/usingvsac/vsacfhirapi.html)
- **Serving architecture.** VSAC is a source of FHIR ValueSet definitions. The adapter packages them out of process. This reuses manifest hash verification, canonical and business-version lookup, session layering, and the existing expansion engine. Pinning a package digest gives a stable serving snapshot and allows rollbacks. The authored profile keeps all compose version pins. The explicit FHIRsmith-compatible profile removes the 2,137 include/exclude pins present in this mirror. It preserves each ValueSet's business version and the order of its concepts.

## Run the adapter

Place the UMLS API key in the ignored repository `.env` as `VSAC_API_KEY` or supply it through the environment. For all current ValueSets and all current CodeSystems exposed by NLM, use `--current-only --all-code-systems`. An online import also fetches available CodeSystem editions referenced in the selected ValueSets, including historical editions named by authored pins. A deployment can declare other editions independently. Omitting `--current-only` retrieves historical business versions of the selected ValueSets as well.

```sh
python tools/import_vsac.py --current-only --all-code-systems --output state/vsac

python tools/import_vsac.py --output state/vsac \
  --canonical http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1267.17 \
  --code-system 'https://nahdo.org/sopt|9.2'

python tools/import_vsac.py --sqlite /path/to/vsac-valuesets.db \
  --output state/vsac --system-versions server-default
```

Add the printed `resource` object to the manifest's `resources` array and start the server with that manifest. Include the same entry in `r5_resources` for the R5 catalog. Replace any older copies of the same ValueSet definitions in that profile. Keep independently required CodeSystems. Repeat the import to create the next snapshot, then restart with its manifest entry. A failed fetch leaves the previously published package usable. [Importer](../../tools/import_vsac.py) · [FHIR transport](../../tools/vsac_source.py)

The receipt's `canonicals` and `versions` count ValueSets. `code_system_editions` reports the business version, source content mode and number of included concepts. `referenced_code_systems` lists packaged editions matching each direct include/exclude dependency. An empty list identifies a dependency to check against independently installed packages or native editions. The SQLite mode imports ValueSet history in one consistent read transaction and stays offline by default. Explicit CodeSystem selection can supplement those ValueSets from the API.

NLM can return a fragment. For example, the current CDCREC 1.4 response supplies one concept, while the benchmark's unversioned race-set expansions need the complete hierarchy. Its explicit serving policy selects the separately sourced complete CDCREC 1.3 edition for those unversioned requests and preserves access to the 1.4 fragment by exact version. [Source comparison and coverage checks](../../benchmarks/local-termbox-round0.md#package-code-lookup-coverage)

For the CommonLOINCLabCodes regression, load both `20241009` and `20260403` with the LOINC 2.82 regression profile. Run `python tools/check_vsac_versions.py --base-url http://127.0.0.1:19730/r4` against the serving endpoint. It checks the selected ValueSet version, the known totals of 18,566 and 18,562, and the addition of `1-8` and `12-5` and removal of `32788-2` on both explicit and unversioned validation. Pass `--latest` if a later NLM release has become the default.

| Requested ValueSet version | Selected version | Expansion total | `32788-2` | `1-8` | `12-5` |
| --- | --- | ---: | --- | --- | --- |
| Omitted | 20260403 | 18,562 | Out | In | In |
| 20260403 | 20260403 | 18,562 | Out | In | In |
| 20241009 | 20241009 | 18,566 | In | Out | Out |

R4 and R5 produced these results on the selected executable with the NLM-sourced definitions and LOINC 2.82. The newer definition removes six codes and adds two. [Serving regression](../../tools/check_vsac_versions.py) · [Captured results](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/common-loinc-selected/results.json)


## Measurements after the source checks

On the integrated search binary, EX04 p95 at 50 clients was **29.05 ms for Rust and 422.67 ms for published TermBox**. They used different hosts. All 116 deterministic VSAC requests matched the independent reference. A separate serial experiment used six distinct lists of 2,278–9,497 concepts, three new processes per variant and 144 exact response checks. The first installed-list request had a 35.94 ms median; an immediate repeat had a 0.54 ms median. The corresponding anonymous inline medians were 44.14 and 41.93 ms, including transmission of 150–677 KB per POST. [Upstream run](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/published.log) · [First-use results](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/ex04/first-serial/summary.json)

The catalog experiments measured two costs of installing the full mirror. Type and canonical indexing address catalog scans during a request. Immutable storage with encoded resource bodies addresses catalog startup, memory and large REST pages. [Shipping index](#catalog-index-selection) · [Storage experiment](#large-package-catalog-experiment)

The selected binary separately passed 250 fixed development calls and 34 held-out calls covering inline count-only, deep pages, session supplements, edition switches, duplicate handling and forward/reverse graph queries. For 25 native text cases, both FHIRsmith reference engines (modern classic and SQLite v2) agreed with Rust on every total and every one of the 1,196 ordered rows compared by system, code and display. The separate generic and leading-zero suites passed 42/42 and 12/12. This bounds the search parity evidence to the tested editions, languages and projections. [Fixed development controls](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/test/selected-fixed-development/summary.json) · [Held-out controls](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/test/selected-fixed-evaluation/summary.json) · [Native per-case comparison](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/native-selected/comparison.json) · [Search semantics and provider differences](TEXT-SEARCH-CORRECTNESS.md)

## Core terminology correctness

The Java Validator 7.0.5 ran all 39 suites from the November 18 ecosystem test package against both HTTP interfaces. The same 27 clinical editions and the full VSAC mirror were available to both servers. A pass is an official case outcome. The 22 fixture-aligned International SNOMED cases passed on both R4 and R5 after selecting 20260701. Passing the same fixture can leave differences in optional outputs and diagnostics.

The table is from the selected executable `ec3b76f` (binary `2644ba80…`) on the reduced 1,516-case list. The 13 runner errors are untested cases, not passes. Full-manifest results for a later binary are in [STATUS.md](../../STATUS.md).

| Endpoint | Rust pass | FHIRsmith pass | Rust comparison failures | Java runner errors | Mode skips | Case occurrences |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| R4 | 1,475 | 1,474 | 26 | 13 | 2 | 1,516 |
| R5 | 1,475 | 1,473 | 26 | 13 | 2 | 1,516 |

- **22 International SNOMED comparisons** require the 20260701 edition. Setting that default on the same Rust binary made all 22 pass on each endpoint. One additional US case requires 20260901; the installed US release in this test is 20250901. One inventory case expects a different set of installed SNOMED editions.
- **Two CPT cases** exercise the native ordering of the first 100 codes and a requested 1,100-code page where the fixture assumes a 1,000-code cap. The implementation serves the native source order and honors the requested count. The 13 Java errors concern alternative response specifications; they remain separate from comparison failures.
- **Detailed race.** The only R4 response that changed across all 1,572 captured exchanges when the three earlier VSAC definitions were replaced with the mirror was the detailed-race validation. It now passes the official expectation. On R5, all 1,572 normalized Rust responses stayed equal. FHIRsmith and Rust agree on the full response for the corresponding mirror request. On raw cross-engine exchanges, seven invalid requests per endpoint differ on HTTP 400 versus 422. Both reject them with the corresponding issue. [Portable Rust and FHIRsmith verdicts for all 3,032 occurrences](../../benchmarks/core-mirror-review.json.gz) · [Diagnostic controls](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/official-vsac/adjudication.json) · [Wire comparison](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/official-vsac/wire-comparison.json)

## IG Publisher findings

The original strict comparison between the newly imported mirror on Rust and FHIRsmith recorded 492 differing responses across 3,948 requests. The remaining 3,456 responses matched. Another 207 transcript rows were skipped by the replay harness. The 492 comprise 370 validation/batch calls, 41 expansions, 56 capability documents and 25 resource searches or reads. Each is identified by its original transcript ID in the evidence. The pre-repair results are retained so subsequent changes can be checked in both directions.

| Observed difference | Judgment |
| --- | --- |
| 50 differing validation results across single calls and batch entries | The requests asked for the latest edition. Rust returned the newer installed SNOMED release. The 50 codes exist in the edition chosen by Rust and are absent in the older edition chosen by FHIRsmith. |
| Nine R4 multi-coding validations | The valid SNOMED companion coding satisfies the CodeableConcept check. Rust returns true and a located warning about the unavailable CAP system. FHIRsmith returns false. These type-level calls omit the target CodeSystem. |
| Two English LOINC displays in one expansion | Rust selected an older English label from the Uzbek translation supplement over the native preferred en-US label. Fixed and regression-tested with explicit and configured supplements. |
| Four same-edition SNOMED hierarchy page comparisons | The engines traverse in different orders. All 1,000 distinct codes from the sampled pages belong to the hierarchy, and the exact Rust totals agree with an independent graph traversal. |
| Two required Belgian supplements and one Swedish v2 expansion | Rust correctly rejects the Belgian supplements bound to a different SNOMED module. The Swedish R4 package literally contains a CodeSystem URL ending in `v2-0360\|2.7` and declares 61 codes. Rust expands those codes; the reference interprets the pipe as a version delimiter. |
| Geographic provider instance read | Both the original transcript and maintained FHIRsmith returned `CodeSystem/x-countries`. Rust returned 404 despite supporting the country's terminology. The repaired catalog resolves the established metadata IDs for countries and regions while retaining searches over the executable resource. |
| Other searches, reads and capability statements | Six historical resource reads succeed on Rust where the locally configured FHIRsmith chose another logical ID. Ten searches return the same canonical/version set with different local IDs or unspecified order. Three searches expose a duplicate geographic provider declaration on FHIRsmith. Four differ only by a null version, and Rust correctly returns the authored R4 core `concept-property-type\|4.0.1`. The 56 capability documents advertise the product's own metadata, supported operations and inventories. |

[Validation cases and source checks](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/validation-qa/REPORT.md) · [Search/read/metadata adjudications](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/rest-adjudication.json) · [Expansion source checks](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/publisher-js-mirror/expansion-facts.json)

The remaining expansion differences cover 19 Dutch SNOMED edition selections, five unknown-base-version diagnostics, five truncated LOINC pages on which Rust also returns the exact total, two extension-order differences, one unclosed expansion count and one missing-import diagnostic. For the unclosed case, both engines mark post-coordination as unbounded. Rust reports the 371,737 enumerable concepts; FHIRsmith omits the optional total. [All 41 expansion judgments](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/publisher-js-mirror/expansion-ledger.json) · [FHIR R4 expansion totals](https://hl7.org/fhir/R4/valueset-definitions.html#ValueSet.expansion.total) · [FHIR R4 unclosed expansions](https://hl7.org/fhir/R4/valueset-operation-expand.html)


On the repaired release, **3,457/3,948** ordinary Publisher responses match maintained FHIRsmith under strict normalization. The other **491** differ. Each carries a label written by a script (27 distinct reason strings), and the check reported for them is "unchanged since labelled": it does not show the label is right, and these 491 are not matches. The ledger `benchmarks/publisher-mirror-reviews.json.gz` is stale for any later binary; the current per-call labels are in `benchmarks/status/`. A stored label attaches only when the original transcript checksum and both complete normalized response digests (including HTTP status, method and path) match. Diagnostic differences remain visible. Use the ordinary capture comparison with `--reviewed-differences benchmarks/publisher-mirror-reviews.json.gz` and `--corpus PATH` to reproduce the attached judgments. A changed answer goes back to review. The two repaired responses are identified in the portable ledger. [Machine-readable judgments](../../benchmarks/publisher-mirror-reviews.json.gz) · [Full reviewed comparison and input/output hashes](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/publisher-js-mirror/reviewed-summary.json)


A Dutch IG supplies a direct test of the edition-selection finding. Registering the same default edition family in the JS comparison made 97 of the 177 IKNL responses newly match the existing Rust answers, retained the previous 51 matches and left 29 differences. All 16 explicit Dutch expansion pages agreed on ordered codes and displays. [Per-request control](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/publisher-js-mirror/dutch-family-order/results.json)

## Catalog index selection

The full mirror added 40,267 ValueSets to a catalog that previously contained three curated VSAC resources on each FHIR release. Required supplement checks and CodeSystem enumeration could walk all those unrelated resources. The selected implementation builds ordered per-type lists once per catalog and reuses the canonical index to check required supplements. Request-local resources are evaluated in the same order as before.

In the first paired full-mirror screen (12 serial measurements per endpoint), R4 terminology capabilities p95 fell from 20.62 to 11.69 ms, R5 from 21.05 to 12.58 ms, missing supplement from 12.37 to 0.47 ms, and unknown-code-system validation from 12.06 to 0.72 ms. The two arms had the same complete normalized answer on every control, including private-session isolation. The indexed arm used about 3 MiB more RSS in that run. The selected binary is `2644ba807a30`. We stopped timing the superseded repair-only build after its early cells and measured the selected binary with both repairs and the catalog index. The core, IG and source-bound comparisons use that executable. [Index experiment, full responses and patch](../../../.agent-scratch/fhirsmith-next/runs/catalog-type-4bFUkv)

## Publisher performance

Both Rust builds replayed the same ordered requests and session transitions, on the same eight logical CPUs with jemalloc and the complete mirror. These are serial client-observed timings. Round 0 publishes no TermBox p95 for these IG transcripts. All 3,948 complete normalized Rust responses matched across the two Rust builds; this compares Rust with Rust.

| Transcript split | Calls | Previous Rust p95 ms | Indexed Rust p95 ms | Previous Rust p99 ms | Indexed Rust p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Development R4 | 3,534 | 3.89 | 3.87 | 19.54 | 18.19 |
| Development R5 | 206 | 2.76 | 3.66 | 35.58 | 27.58 |
| Held-out R4 | 71 | 18.19 | 18.30 | 27.90 | 24.05 |
| Held-out R5 | 137 | 6.75 | 11.12 | 20.74 | 15.75 |

Development R4 includes 2,197 CodeSystem validations, essentially flat at 0.60 and 0.61 ms p95. The 223 expansions went from 40.51 to 35.13 ms p95. A Belgian IG's 980 KB supplement upload went from 54.62 to 40.39 ms. The next expansion used that session's supplement and fell from 23.80 to 0.48 ms. The 20 held-out R4 expansions went from 18.70 to 23.63 ms p95 on the first pair. Traces retain the actual client-requested page sizes and transferred bodies.

Three additional R5 passes per build in reverse build order confirmed all 1,029 responses. Development median-run p95 was 4.50 ms before and 4.59 ms after. Held-out median-run p95 increased from **6.49 to 7.06 ms**, with the indexed build slower in all three pairs. Held-out p99 improved in every pair. Instrumentation across all 137 held-out calls showed that only three terminology-capability requests entered the changed catalog methods. In paired, session-matched repeats, the ISO expansion that occupied the initial indexed p95 fell from 10.79 to 7.24 ms at the median. The aggregate regression is reproducible. Its cause is still open under TX-053. [Per-operation p50, p95 and p99 with sample counts](../../benchmarks/publisher-catalog-timings.json) · [Trace controls](../../../.agent-scratch/fhirsmith-next/runs/catalog-type-4bFUkv/REPORT.md)

## Large package catalog experiment

The VSAC mirror makes it possible to test the installed-resource representation independently of terminology computation. We compared the existing eager catalog, immutable SQLite with on-demand JSON decoding, and the same catalog with pre-encoded resource bodies for eligible REST reads. The experiment compiled the R4 mirror once in 10.07 s and checked all 40,267 complete FHIR bodies and their source order. A cross-kind control exercised 51 ordered responses and six logical-ID rewrites. Across 167 query inputs, six sweeps and three processes per arm, all 12,024 answers agreed on total and ordered content. The figures below are in-process catalog measurements. The full-server Round 0 and Publisher runs use the production catalog index.

| Measurement | Eager package | SQLite, decode per read | SQLite, serve encoded body |
| --- | ---: | ---: | ---: |
| Median open with package verified by the eager loader or SQLite file verified at installation | 7,956 ms | 0.87 ms | 1.32 ms |
| Ready process RSS | 2,696 MiB | 6.2 MiB | 4.9 MiB |
| Warm exact version read p95 | 0.110 ms | 0.217 ms | 0.044 ms |
| Warm full version history p95 | 6.30 ms | 13.85 ms | 0.59 ms |
| Warm 25-resource page p95 | 2.06 ms | 4.50 ms | 0.18 ms |
| Warm 1,000-resource page p95 | 38.76 ms | 66.40 ms | 5.74 ms |
| First-sweep exact version read p95 | 0.085 ms | 0.778 ms | 0.628 ms |

Reading and verifying the entire SQLite file at every open took 627 ms. Eager startup had already read the package when the first-lookups timer began. The large-list savings depend on serving encoded bytes directly. Decoding each row in SQLite made warm page and history queries slower. Eager counting also remained fastest at 1.4 μs against 2.5 μs for the serialized path.

**Decision.** Keep the measured type/canonical index in the shipping engine. Defer the optional compiled REST catalog. Revisit it if measured production catalog startup, memory or resource-read traffic warrants it. [Portable measurements](../../benchmarks/catalog-storage.json) · [Experiment, controls and raw data](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration/catalog-experiment/DECISION.md)

The optional [experimental source patch](../../benchmarks/catalog-storage.patch) includes the compiler, both Rust readers, a driver that checks the answers across arms, and a reproduction recipe. The measured eager catalog source matches commit `a952360`. In a disposable checkout, apply the patch and build with `cargo build --release --bin catalog_probe --bin catalog_wire`. Run `python3 tools/catalog_storage_bench.py --package "$PACKAGE_DIR" --out "$RESULTS_DIR"` with the imported package and a new result directory.

**Generality.** The catalog selects a versioned FHIR definition. Expansion and validation still execute its composition over edition-local concepts, typed incoming and outgoing relationships and request-local definitions. An anonymous inline ValueSet uses that path immediately. The graph experiments cover forward, reverse and grouped edges. Richer VCL syntax and first-use latency of arbitrary multi-hop expressions remain separate work. [Graph experiments and execution interfaces](ARCHITECTURE-DECISION.md#data-structures-and-execution)
