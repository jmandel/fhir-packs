# Health Samurai FHIR TX Benchmark

For the integrated server and a per-case comparison against published TermBox p95, see the [current Round 0 scorecard](IMPLEMENTATION-PLAN.md#round-0-scorecard). The tables here retain the original engine measurements.

The original local R4 binary passed 18 of the authors’ 20 Round 0 preflights. A later build added `ConceptMap/$translate` and passed the two remaining preflights. Across the two builds, all 20 published cases have measurements at 1, 10 and 50 virtual users. A passing preflight establishes the published known-input assertions. The randomized pool can still produce unsupported requests, empty results or different clinical decisions.

The follow-up study runs all 20 cases on one later executable and breaks down latency by input pattern, concurrency, and Publisher request mix. [Tail latency and architectural proposals](TAIL-LATENCY.md)

## Workload and host

The benchmark uses the authors’ unmodified k6 requests, JSON input pools, known-input preflight and timed checks from commit `78bdffa769e21ac5d654f5dad412d1becf9d7e57`. k6 v1.6.1 runs on loopback against a frozen optimized native executable with SHA-256 `86f91741c5b51c74b18e3271bbefafc1db9e6fff1e6276ca205df7008e6d4239`. The server and load generator share a Linux AMD Ryzen 5 3600, with 6 physical cores and 12 logical CPUs. Round 0 used macOS on an Apple M3 with eight cores and Docker Desktop. The local run measures the native process directly. It has no cAdvisor container metrics, leaderboard score or cross-server rank. [Pinned benchmark repository](https://github.com/HealthSamurai/tx-benchmark/tree/78bdffa769e21ac5d654f5dad412d1becf9d7e57) · [Published methodology](https://healthsamurai.github.io/tx-benchmark/methodology/) · [Round 0 results](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/)

The warm-up uses 10 virtual users for five seconds. Each passing case then runs at 1, 10 and 50 virtual users for 30 seconds per level, with no think time. The driver waits five seconds between cases and takes the host's shared timing lock around each measured cell. It invokes k6 directly and retains the authors’ per-cell JSON summary. Prometheus export and container orchestration are omitted. Input selection is randomized by the published scripts. Each request targets only the local endpoint at `127.0.0.1:19888/r4`. The k6 archive SHA-256 is `68df4958a1b089dc6f70a234e07c7ec818922f83b261ca24f3abf79882b13343`. [Published runner](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/scripts/run.ts) · [k6 release](https://github.com/grafana/k6/releases/tag/v1.6.1)

## Terminology data

| Data | Published release | Installed release |
|---|---|---|
| SNOMED International | 20260201 | 20260701, default confirmed by live lookup |
| SNOMED US | 20260301 | 20250901 |
| SNOMED UK | 20260211 | 20230412 |
| LOINC | 2.82 | 2.82 |
| RxNorm | March 2026 | 03022026 |

All seven published FHIR package versions were installed for R4. They are core 4.0.1, THO 7.0.1, US Core 6.1.0, VSAC 0.24.0, IPS 2.0.0 and 1.1.0, and PHIN VADS 0.12.0. The original package inventories included ValueSets and CodeSystems. The translation retest also loaded ConceptMaps from the same package archives. The three SNOMED editions differ from the published releases, which limits external comparison of content, search selectivity, expansion sizes and timings. [Published dataset versions](https://healthsamurai.github.io/tx-benchmark/data/)

The formal run's International SNOMED 20260701 SQLite database has neither embedded word tables nor an adjacent `.words` index. Its text-filter timings therefore include the provider's fallback search. LOINC 2.82 has the embedded `text_word`, `text_word_count` and `text_word_meta` tables. RxNorm and US SNOMED have adjacent word indexes. These index configurations stayed fixed throughout the 54 measured cells. A separate 50-VU EX03 control measured 6.20 req/s and p95 20,204 ms without the sidecar, and 327.72 req/s and p95 203 ms with it. The top-100 overlap was 57 members for “diabetes” and four for “infection”; the total also changed by one for “a”. The control uses another binary and selects different search results. Its speedup cannot be applied to the formal matrix. [Paired index controls](BENCHMARKS.md)

## Reproduction

The disk-backed run directory is `../.agent-scratch/fhirsmith-next/runs/healthsamurai`. It contains the frozen server and manifest, raw k6 logs, the pinned upstream checkout, the k6 binary, the seven package-inventory hashes, native edition hashes and the lock-aware driver. The relevant summaries are under `upstream/results/local/fhirsmith-next`. The directory `superseded-us-default` contains an initial setup check that used the US default. It is excluded from every reported measurement. Replaying the final manifest requires local access to the listed terminology data.

With that server running at the manifest's loopback address, the published preflight and the full local timing driver can be invoked from the run directory:

```sh
export TMPDIR="$PWD/tmp" K6_NO_USAGE_REPORT=true
cd upstream
../k6-v1.6.1-linux-amd64/k6 run -e BASE_URL=http://127.0.0.1:19888/r4 \
  -e SERVER_NAME=fhirsmith-next -e RUN_ID=local preflight/run.js
cd ..
bash run.sh
```

### Replaying the source-bound assertions

The five disputed families have a deterministic audit that preserves each original assertion and checks the actual answer against exact input and source fingerprints. A fresh launch uses the chosen R4 executable, installed editions, package contents and resolution settings. It starts with an empty session store. An existing endpoint can be observed with `--base`; its deployed source binding is unverified.

```sh
python tools/adjudicate_tx_benchmark.py --manifest "$MANIFEST" \
  --pools "$RUN/upstream/k6/pools" --binary "$SERVER" --output "$RUN/adjudication.json"
python tools/report_tx_benchmark.py "$RUN" "$SUMMARY_JSON" "$REPORT_MD"
```

The report discovers `$RUN/adjudication.json` or accepts another ledger through `--adjudication`. Exit codes from the scorer are 0 for verified, 1 for a wrong answer and 2 for unverified coverage. The report identifies the audited binary and its relationship to each timed executable. A deterministic replay cannot identify which sampled k6 iteration elicited a particular response.

For regeneration, run `python tools/build_tx_benchmark_expectations.py "$MANIFEST" "$RUN/upstream/k6/pools" /path/to/tx-expectations.json.gz`. The independent VSAC reference contains the input, system, ordered codes and total for all 116 requests, using JavaScript FHIRsmith at commit `32e35f4d7aac726148d812155359467cd7d6c48b`. The builder independently reconstructs SNOMED predicate sets and translation targets from the native relationship tables and authored package maps. [Input expectations](../../benchmarks/tx-expectations.json.gz) · [Independent VSAC reference](../../benchmarks/tx-vsac-reference.json.gz) · [Recorded five-family replay](../../benchmarks/tx-adjudication.json.gz)

## Measured results

Completed 54 cells and 970,811 iterations. Each table cell shows **p95 latency in milliseconds / requests per second**. Rates include all completed responses, including errors. The machine-readable record also contains p50, p99, mean, min, max, check counts and the HTTP error rate for each cell. [Local measurements](../../benchmarks/tx-benchmark.json)

| Case | Preflight | 1 VU | 10 VUs | 50 VUs |
|---|---|---:|---:|---:|
| FS01 · ValueSet and CodeSystem search | pass | 7.14 / 216.5 | 14.99 / 1618.7 | 30.44 / 2586.2 |
| LK01 · SNOMED lookup | pass | 5.18 / 247.5 | 17.76 / 684.7 | 87.35 / 616.1 |
| LK02 · LOINC lookup | pass | 4.65 / 252.9 | 23.91 / 615.8 | 93.25 / 583.6 |
| LK03 · Package CodeSystem lookup | pass | 3.15 / 840.2 | 4.56 / 5624.6 | 16.14 / 5155.5 |
| LK04 · RxNorm lookup | pass | 2.53 / 555.6 | 15.63 / 834.5 | 73.81 / 732.4 |
| LK05 · Unknown SNOMED lookup | pass | 3.39 / 341.6 | 17.82 / 916.2 | 56.45 / 966.9 |
| VC01 · SNOMED implicit ValueSet validation | pass | 11.09 / 121.4 | 20.21 / 622.3 | 184.52 / 404.7 |
| VC02 · SNOMED code and display | pass | 24.82 / 72.1 | 20.48 / 613.3 | 136.94 / 499.7 |
| VC03 · SNOMED hierarchy membership | pass | 36.01 / 62.5 | 35.33 / 550.1 | 110.04 / 561.7 |
| EX01 · SNOMED implicit paged expansion | pass | 88.16 / 27.7 | 166.28 / 136.1 | 955.78 / 86.7 |
| EX02 · SNOMED hierarchy filters | pass | 23.32 / 114.8 | 83.18 / 289.2 | 278.08 / 288.6 |
| EX03 · SNOMED text search | pass | 1426.04 / 5.3 | 11268.87 / 5.2 | 15329.55 / 8.4 |
| EX04 · VSAC expansion | pass | 172.21 / 15.1 | 279.05 / 87.3 | 783.41 / 86.5 |
| EX05 · Intensional SNOMED expansion | pass | 26.39 / 89.8 | 67.68 / 324.0 | 252.20 / 298.8 |
| EX06 · Intensional RxNorm expansion | pass | 48.58 / 75.1 | 99.57 / 424.6 | 203.08 / 415.9 |
| EX07 · Multi-system text expansion | pass | 92.06 / 23.5 | 271.56 / 76.2 | 864.42 / 73.4 |
| EX08 · Combined SNOMED filters | pass | 283.87 / 9.6 | 962.66 / 37.6 | 2154.91 / 36.2 |
| SS01 · SNOMED subsumption | pass | 3.42 / 350.9 | 11.25 / 1038.4 | 57.31 / 938.3 |
| CM01 · SNOMED replacement translation | skip | — | — | — |
| CM02 · Package ConceptMap translation | skip | — | — | — |

### Comparison with published servers

These are 50-client p95 latencies in milliseconds. Local throughput includes all completed responses. The local build used native Linux on a Ryzen 5 3600. The published servers used Docker on an Apple M3, with different SNOMED editions. The local EX03 row used the fallback search. The table preserves the original measured runs. [Published Round 0 comparison](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/) · [Local samples and check counts](../../benchmarks/tx-benchmark.json)

| Workload | Ours (ms) | Local req/s | Local HTTP failure rate | Local failed checks | Termbox (ms) | Hades (ms) | FHIRsmith (ms) | Ontoserver (ms) | Snowstorm (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| SNOMED lookup | 87.3 | 616.1 | 0.00% | 0 / 37,058 | 14 | 23 | 17 | 298 | 436 |
| SNOMED offset page | 955.8 | 86.7 | 0.00% | 0 / 5,330 | 275 | 142 | 25,270 | 825 | 4,650 |
| SNOMED text, local fallback | 15,329.5 | 8.4 | 0.00% | 0 / 616 | 437 | 255 | 51,740 | 9,880 | 2,710 |
| VSAC expansion | 783.4 | 86.5 | 0.00% | 23 / 7,962 | 423 | 48,600 | 1,440 | 29,140 | 1,360 |
| Multi-system text | 864.4 | 73.4 | 0.00% | 0 / 6,879 | 114 | 35,460 | 31,050 | 4,490 | — |
| SNOMED subsumption | 57.3 | 938.3 | 0.00% | 0 / 56,382 | 11 | 18 | 13 | 1,520 | 231 |

A subsequent same-edition EX03 retest corrected fallback membership and added bounded reuse of complete native rankings. At 50 clients, the indexed deployment reached 289 requests/s at 279 ms p95 (0/8,744 HTTP failures), while fallback reached 14.4 requests/s at 8.14 s p95 (0/504 HTTP failures). Both passed every published timed check. [Retest and full membership results](BENCHMARKS.md#correctness-handoff-performance-retest)

### Throughput and pooled checks

Each row reports completed requests per second including failures, p95 latency, HTTP failure rate, and the number of failed assertions out of all assertions. An HTTP 200 expansion can still fail the nonempty-result assertion. The two translation cases were excluded at the original preflight. Their revised measurements appear separately.

| Case | VUs | Requests/s | p95 (ms) | HTTP failures | Failed assertions / total |
|---|---:|---:|---:|---:|---:|
| FS01 original | 1 | 216.5 | 7.14 | 23.61% | 3,068 / 12,992 (23.61%) |
| FS01 original | 10 | 1618.7 | 14.99 | 22.43% | 21,792 / 97,152 (22.43%) |
| FS01 original | 50 | 2586.2 | 30.44 | 21.98% | 34,856 / 158,582 (21.98%) |
| EX02 original | 1 | 114.8 | 23.32 | 0.00% | 12 / 10,335 (0.12%) |
| EX02 original | 10 | 289.2 | 83.18 | 0.00% | 37 / 26,076 (0.14%) |
| EX02 original | 50 | 288.6 | 278.08 | 0.00% | 42 / 26,220 (0.16%) |
| EX04 original | 1 | 15.1 | 172.21 | 0.00% | 6 / 1,365 (0.44%) |
| EX04 original | 10 | 87.3 | 279.05 | 0.00% | 19 / 7,899 (0.24%) |
| EX04 original | 50 | 86.5 | 783.41 | 0.00% | 23 / 7,962 (0.29%) |
| EX05 original | 1 | 89.8 | 26.39 | 0.00% | 16 / 8,088 (0.20%) |
| EX05 original | 10 | 324.0 | 67.68 | 0.00% | 61 / 29,235 (0.21%) |
| EX05 original | 50 | 298.8 | 252.20 | 0.00% | 54 / 27,138 (0.20%) |
| CM01 original | — | — | — | skipped | — |
| CM02 original | — | — | — | skipped | — |
| FS01 revised | 1 | 224.9 | 6.98 | 0.00% | 0 / 13,494 (0.00%) |
| FS01 revised | 10 | 1857.2 | 8.91 | 0.00% | 0 / 112,308 (0.00%) |
| FS01 revised | 50 | 2339.1 | 30.81 | 0.00% | 0 / 141,718 (0.00%) |
| CM01 revised | 1 | 2637.8 | 0.30 | 0.00% | 2,144 / 158,270 (1.35%) |
| CM01 revised | 10 | 13513.6 | 3.45 | 0.00% | 10,500 / 810,912 (1.29%) |
| CM01 revised | 50 | 16495.8 | 5.80 | 0.00% | 12,862 / 989,942 (1.30%) |
| CM02 revised | 1 | 2865.1 | 0.26 | 0.00% | 1,218 / 171,904 (0.71%) |
| CM02 revised | 10 | 24214.1 | 0.50 | 0.00% | 10,196 / 1,452,864 (0.70%) |
| CM02 revised | 50 | 32768.0 | 3.02 | 0.00% | 13,883 / 1,966,198 (0.71%) |

### Focused FS01 retest

The revised binary (`78c95ef06d413358e653ee89bba70450613b53845bd114ee5c64391a2584f0a0`) ran the same published preflight, five-second warm-up and three 30-second cells against the byte-identical manifest. Its measurements are separate from the original 54-cell matrix. A deterministic replay checked the request and index for every one of the 1,800 pool entries. HTTP status counts were {200: 1800}. 0 of 3,600 published assertions failed. Raw artifacts reside in `../.agent-scratch/fhirsmith-next/runs/healthsamurai-fs01-retest`.

### Untimed semantic checks

A separate deterministic replay runs after timing. It retains the published request builders and per-case assertions, records each HTTP response, and checks subsumption against the result supplied in the authors’ input pool. The JSON record includes sample size, statuses and failed assertions for each case.

All 1,800 FS01 requests were replayed. The 400 `_summary=true` searches returned HTTP 400. The remaining 1,400 returned HTTP 200. The negative-search rate explains the pooled FS01 failures.

SS01 returned the pool’s expected relation for 773 of 775 inputs. Its published timed assertions check HTTP 200 and the Parameters resource type. The two differing labels are the same pair reversed. A recursive query of active is-a relationships found no ancestry in either direction between 773094000 and 723065009 in International 20260701. In International 20250201, 773094000 was an ancestor of 723065009. The exact International 20260201 relationships could not be verified locally.

VC01 and VC02 each returned true on all 2,000 entries in their respective code and code-and-display pools. The 279-entry package lookup pool also passed every direct check.

Nonempty-result checks failed for 1/256 EX02 inputs, 1/116 EX04 inputs and 6/954 EX05 inputs. Each returned HTTP 200 with an empty expansion. EX02 and EX05 reduce to three condition pairs beneath SNOMED concept 74732009. Independent traversal and exact active attribute joins found zero members for all three pairs in both July 2026 and February 2025. EX04 filtered the VSAC ValueSet ending in 1078.781 using “triptan”. Of 2,357 stored displays, 158 contain those letters and zero have a word beginning with them. This distinguishes substring matching from the server’s token-prefix behavior for this case.

Pinned FHIRsmith independently returned zero members for each of the three SNOMED condition pairs on both International 20260701 and 20250201. With the same VSAC ValueSet and March 2026 RxNorm, it returned zero for “triptan” and a total of 76 for “sumatriptan”. The raw controls are in `../.agent-scratch/fhirsmith-next/runs/ex-indep/pinned.log`; all eight observations are included in the structured measurements.

### ConceptMap retest

The revised binary (`d68f0b9a090d8e3468bb346871a687aec59ae5ab5d84ae0b622aef53bb4b94c2`) passed both original translation preflights and ran six 30-second cells with the published k6 scripts. The original 54-cell matrix and preflight skips remain above. The manifest and package archives are the same. The revised package loader ingests the authored ConceptMap resources. The side-by-side table includes raw throughput and failed assertions for these cells.

An independent audit sent all 228 CM01 and 430 CM02 requests in pool order. It compared each boolean result and the complete list of target systems, target codes and R4 equivalences against the International 20260701 association rows or the authored package maps. The CM01 known input 225983005 resolves to 441207001 in the native cache. The benchmark source comment names 40845000; its preflight checks only that translation succeeds.

| Case | Pool | Positive source mappings | Expected negative | Exact decision and all targets |
|---|---:|---:|---:|---:|
| CM01 | 228 | 222 | 6 | 228 |
| CM02 | 430 | 424 | 6 | 430 |

The published timed checks require a positive result for every pool input. Six CM01 inputs lack a replacement row in the installed edition. Six CM02 IPS elements explicitly declare `unmatched` without a target code. Consequently a semantically correct negative result fails one timed assertion. Per-input evidence and the native source control are in `../.agent-scratch/fhirsmith-next/runs/healthsamurai-cm-retest/oracle`. [Source-audit runner](../../tools/audit_tx_benchmark_maps.py)

### Source-bound adjudication

An independent untimed replay scored this R4 executable (`2644ba807a30053b8a2fc7f642c0b315cc1b78125a5a6dfbb27314e2bea0380a`). The raw column counts requests failing an original assertion in this deterministic replay. The timed k6 assertion totals appear above.

| Case | Expected inputs | Raw failures | Verified negative answers | Semantic pass | Fail | Unverified |
|---|---:|---:|---:|---:|---:|---:|
| EX02 | 256 | 1 | 1 | 256 | 0 | 0 |
| EX04 | 116 | 1 | 1 | 116 | 0 | 0 |
| EX05 | 954 | 6 | 6 | 954 | 0 | 0 |
| CM01 | 228 | 6 | 6 | 228 | 0 | 0 |
| CM02 | 430 | 6 | 6 | 430 | 0 | 0 |

EX04 had 0 discrepancies against the independent reference's total or ordered visible codes. For filtered positives, the reference uses a particular text-matching policy. A disagreement requires a source-level finding before it can certify a speed comparison. The SNOMED checks cover exact total, distinct returned codes, page size, served edition and eligibility of every member. Translation checks cover the boolean decision and the complete set of returned target systems, codes and equivalences, including authored unmatched entries. [Pinned expectations](../../benchmarks/tx-expectations.json.gz) · [Scorer](../../tools/adjudicate_tx_benchmark.py)

Semantic attribution is unverified for these historical timing cohorts (original matrix, FS01 retest, CM retest). Their executable hashes differ from the audited candidate.
