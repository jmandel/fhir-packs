# Selection experiment on Round 0 and IG Publisher traffic

The experiment compares the corrected Rust engine on main (code at `d9f7a20`), the selection branch (code at `c9ca408`) and local TermBox `0.10.1-SNAPSHOT+9fb97ee`. The selection builds execute a general intersection between an edition's word index and the IDs selected by a ValueSet. When the page needs ranking, they can retain a bounded window. Both Rust arms ran with computed-answer reuse off.

### Where SQLite participates in text search

The measured International SNOMED and RxNorm editions carry a `.words` SQLite file. LOINC 2.82 embeds the same word index. SQL equality and range lookups on `text_word` retrieve compressed concept-ID postings for words, prefixes and stems. Rust intersects or probes those postings, scores eligible designations and selects the requested ranked window. Both Rust builds already use that index. An edition without it can use a trigram FTS5 `MATCH` query for a query fragment of at least three characters. Shorter fallback fragments use a substring scan. [Index loader and lookup](../src/edition/search.rs)

### FTS5 with the same candidate semantics

The [text-search scope](selection-search-scope.md) describes the matching rules, exactly which queries the workloads contain, and the broader FTS5 capabilities this experiment leaves open.

We also built a full concept-level FTS5 challenger. Each rowid represents the same SNOMED concept ID used by the existing index. The index uses the existing English normalization and separates word and stem tokens. SQLite can drive from a text match or a ValueSet's list of IDs. We checked candidate-set equality on 42 combinations of text and scope and on five paired sweeps of all 141 distinct published EX03 terms. Each measurement materializes the matching ID set. Ranking, designations, rendering and HTTP sit outside this test.

| Candidate retrieval, ms | Existing postings | FTS5 |
|---|---:|---:|
| Median of 141 per-term medians, unrestricted | 0.088 | 0.230 |
| p95 of 141 per-term medians, unrestricted | 1.35 | 3.13 |
| Broad prefix `di`, 157,927 IDs, median | 8.69 | 22.23 |
| `di` inside a 30-ID ValueSet, median | 0.640 | 0.464 |
| `di` inside a 30,000-ID ValueSet, median | 6.39 | 18.83 |
| `kidney disease`, unrestricted, median | 0.365 | 0.266 |

The 141-term column above uses ordinary FTS5 MATCH. An additional FTS plan that proves when a prefix can reduce to a stem lookup achieved p50/p95 of 0.165/3.17 ms. Even giving FTS the better of the two plans per term after measurement, existing postings won 106 terms and FTS won 35. A 534,402-concept FTS index took 5.84 seconds to build from already normalized word/concept postings. It occupied 42.14 MB on disk (36.26 MB of live pages) versus 20.25 MB for the existing sidecar, which also contains per-concept word counts. The timings cover warm candidate retrieval on one English edition. They support retaining the existing provider for this workload and keeping its contract simple enough to substitute FTS where justified. [Plans, measurements and storage accounting](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/fts5-challenger/RESULTS.md) · [SQLite FTS5](https://www.sqlite.org/fts5.html)

## What we checked

- Replayed every distinct method, URL and request body in all 20 published Round 0 families on both Rust binaries. All 28,697 returned the same HTTP status and normalized JSON. The comparison preserves array order, codes, displays and totals. It removes generated expansion UUIDs and timestamps. The same comparison passed on 4,090 additional generated requests across EX03, EX04, EX07 and EX08.
- Replayed 20 published windows from each of the four affected families on FHIRsmith classic and SQLite-v2. Both matched all 80 complete Rust pages, including order, offset and presence or absence of totals. In 41 windows all three omitted the total. Together the windows returned 4,902 rows. These independent controls exercise the changed operators on actual traffic.
- Checked a separate fixed mixed workload of 168 distinct requests across all 20 families, including 48 additional controls. It is a targeted stress mix. Its percentiles describe that mix. The serial IG Publisher replays preserve the captured request chains and use the full Publisher catalog.
- The host is a Ryzen 5 3600. The same CPU set serves both Rust arms and the local TermBox application plus PostgreSQL. A separate CPU set runs the load generator. Each service restarts between blocks. The engines share seven FHIR packages, international SNOMED CT 20260701, LOINC 2.82 and RxNorm 03022026. Local TermBox does not carry the additional US and UK SNOMED editions present in the wider Rust catalog. Published TermBox values come from the upstream Apple M3 run and provide a separate target. [Published target data](round0-selected.json)

The [per-case answer table](selection-answers.md) gives the external agreement counts for each of the 20 published families.

## Merge decision

Promoted the combined source `133fbd2` into local main in `615c116`. The accepted change improves published SNOMED search, preserves source-correct answers, and lowers p95 on the fixed mixed distribution. The [portable FTS5 experiment](selection/fts5-candidates.md) landed as a benchmark artifact. The two candidate representations remain independently testable.

All 234 timing cells completed. Every one of 2,393,525 original Rust and 2,402,665 selection responses matched its engine's independently captured status and body hash. Local TermBox matched on 873,126 of 873,394, with under-load response variants retained. No arm had a transport failure or 5xx in these cells. All 268 TermBox variants occurred on EX03. Timed Rust traffic reached every selected input. Local TermBox timed 2,655 of 6,576 EX01 inputs and 2,410 of 2,554 generated EX04 inputs; its independent untimed replay reached every input in both. The upstream benchmark's own pass/fail checks are reported separately in the archive. The final combined executable then passed its own 180,540 timed status/body checks. [Final matrix audit](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/timing/final-audit.json)

Two initial signals prompted longer trials. For EX01 unfiltered SNOMED expansion the extended selection p95s were 72.6–74.6 ms versus 73.5–83.2 ms for main. For generated EX08 the extended ranges were 45.1–46.0 ms versus 44.7–46.1 ms. Neither longer comparison reproduced the separation suggested by the initial screens.

## What improved and where TermBox leads

Selection had a lower p95 range than local TermBox on 18 of the 20 published cases. The other two ranges overlapped. On FS01 catalog search, Rust was slower in each paired round. On LK02 LOINC lookup the ordering depended on the round. Against the published Apple M3 targets, Rust beat 16 of 20. Its remaining misses are FS01 catalog search, LK02 LOINC lookup, EX04 VSAC expansion and EX07 multi-system text expansion.

The branch's largest direct gain over the original Rust executable is EX03 single-system SNOMED search, from 143.8–159.1 to 55.1–57.8 ms. On published EX07 it improved from 144.4–145.4 to 132.0–134.1 ms. The different generated EX07 population exposes a gap that survives checking the exact returned rows. On 74 generated inputs for which all engines returned identical nonempty ordered rows, offsets and total presence, selection took 250.9–319.0 ms and local TermBox took 191.3–209.9 ms. On the 157 equivalent generated EX03 inputs, selection took 30.9–37.3 ms and TermBox took 123.9–133.1 ms. In contrast, all 1,702 published EX07 inputs differed from TermBox on ordered rows. [Matched generated timings](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/answers/qualified-generated-latency.md) · [All-family results](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/timing/RESULTS.md)

The local TermBox comparison also has meaningful controls where Rust supplies additional information. On 862 published EX08 inputs with identical ordered concept rows, selection took 38.5–40.5 ms versus 106.4–115.5 ms on TermBox. Rust also supplied a total on each input. The original Rust build was already at 38.1–38.6 ms on those same inputs. [Matched published timings](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/answers/qualified-latency.md)

## Round 0 at 50 clients

Each range below spans three trials, in milliseconds. Lower is faster. The original four expansion cases ran for 15 seconds per trial. The other 16 used five-second screens, and the generated expansion cases used six seconds. The published TermBox column is the historical 30-second Apple M3 result. Rust used the edition word indexes with expansion ordering off and computed-answer reuse disabled. Separate runs rotated the order of the three engines and the cases. The upstream cases have no single published traffic weight, so the 20 case p95s are reported individually.

| Case | Query | Main p95 | Selection p95 | Local TermBox p95 | Published TermBox p95 |
|---|---|---:|---:|---:|---:|
| FS01 | ValueSet and CodeSystem search | 44.6–50.7 | 43.0–50.7 | 34.1–44.8 | 26.2 |
| LK01 | SNOMED lookup | 12.2–14.2 | 12.1–12.8 | 13.1–32.4 | 13.7 |
| LK02 | LOINC lookup | 15.0–17.1 | 15.1–16.9 | 15.0–19.5 | 14.3 |
| LK03 | Package CodeSystem lookup | 7.8–8.6 | 7.9–8.6 | 12.7–20.1 | 15.8 |
| LK04 | RxNorm lookup | 8.7–10.0 | 8.5–8.6 | 12.4–13.1 | 12.1 |
| LK05 | Unknown SNOMED lookup | 5.8–6.3 | 5.8–6.1 | 15.7–18.8 | 13.5 |
| VC01 | SNOMED implicit ValueSet validation | 8.1–9.0 | 8.3–9.1 | 15.1–15.7 | 14.2 |
| VC02 | SNOMED code and display | 8.6–10.4 | 8.6–9.8 | 13.6–41.9 | 13.5 |
| VC03 | SNOMED hierarchy membership | 8.6–10.4 | 8.7–10.0 | 17.5–24.9 | 13.6 |
| EX01 | SNOMED implicit paged expansion | 75.5–84.9 | 83.1–87.5 | 469.0–627.6 | 274.7 |
| EX02 | SNOMED hierarchy filters | 17.0–18.9 | 17.1–19.5 | 129.3–185.8 | 81.7 |
| EX03 | SNOMED text search | 143.8–159.1 | 55.1–57.8 | 523.9–652.7 | 436.6 |
| EX04 | VSAC expansion | 518.3–541.0 | 537.8–542.1 | 750.1–1016.6 | 422.7 |
| EX05 | Intensional SNOMED expansion | 17.3–17.9 | 17.0–18.3 | 115.2–148.7 | 62.4 |
| EX06 | Intensional RxNorm expansion | 37.5–41.1 | 37.4–38.4 | 125.2–188.4 | 92.1 |
| EX07 | Multi-system text expansion | 144.4–145.4 | 132.0–134.1 | 223.1–356.3 | 114.0 |
| EX08 | Combined SNOMED filters | 39.6–40.8 | 39.6–42.0 | 107.1–116.4 | 57.5 |
| SS01 | SNOMED subsumption | 6.0–6.2 | 6.0–6.1 | 12.6–16.9 | 10.9 |
| CM01 | SNOMED replacement translation | 6.2–6.6 | 6.1–6.6 | 7.9–8.4 | 9.8 |
| CM02 | Package ConceptMap translation | 6.4–6.7 | 6.5–8.2 | 8.4–10.9 | 9.7 |

### Generated expansion traffic

The following inputs were generated independently of the published pools. The timing driver drew from 512 EX03, 2,554 EX04, 512 EX07, and 512 EX08 inputs. Repetitions within a timing window are possible. The historical TermBox run used a different input population.

| Case | Query | Main p95 | Selection p95 | Local TermBox p95 | Published TermBox p95 |
|---|---|---:|---:|---:|---:|
| EX03 | SNOMED text search | 46.5–53.6 | 33.5–42.1 | 128.3–145.1 | — |
| EX04 | VSAC expansion | 72.3–74.2 | 70.5–76.3 | 380.7–502.0 | — |
| EX07 | Multi-system text expansion | 334.6–394.8 | 309.3–362.3 | 200.3–232.8 | — |
| EX08 | Combined SNOMED filters | 45.3–47.1 | 47.8–51.9 | 109.4–121.0 | — |

### Final executable

The table above compares the original main and selection executables. The corrected release also ran three 50-client trials on the four affected cases plus catalog search. Its p95 ranges were EX03 53.7–57.2 ms, EX04 538.3–545.6 ms, EX07 130.6–143.7 ms, EX08 38.5–42.0 ms, FS01 43.1–46.8 ms. All 180,540 timed responses matched the corrected executable's independently obtained HTTP status and stable response hash. Catalog search serves source-preserving ValueSets in these trials. [Final per-cell qualification](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/combined/timing/checks.json)

## Mixed traffic

Each run used the same 168 requests six times at 50 clients. The order changed per round and was identical across arms within that round. Latency includes reading the entire response. All 9,072 requests returned an HTTP response.

| p95 in ms, range over three trials | Main | Selection | Local TermBox |
|---|---:|---:|---:|
| All 1,008 requests per trial | 154.9–161.6 | 131.7–144.3 | 370.5–1,213.0 |
| 180 successful lookup requests per trial | 9.3–10.9 | 10.0–13.5 | 364.6–1,059.4 |

Each Rust arm gave the same normalized answer for each of the 168 inputs on every repetition. Both Rust arms and TermBox agreed on all 30 distinct positive lookup displays. Other details of a lookup response can differ. Among 68 distinct expansion inputs, local TermBox agreed with Rust on 20 ordered pages, on 26 pages by code membership, and on 23 totals including joint omission. These counts preclude treating the whole mixed p95 as timing identical work.

## IG Publisher traffic

The original Publisher chains contain 3,948 executable calls and 271 expansions. Every expansion omits the operation-level text filter. Replaying the four cohorts on each Rust build three times produced identical statuses and normalized bodies on every call. The three-trial p95 ranges overlap in every cohort. The branch has no demonstrated Publisher p95 gain.

| Publisher cohort | Calls | Main p95, ms | Selection p95, ms | Local TermBox p95, ms, one trial | TermBox HTTP 200 / attempted |
|---|---:|---:|---:|---:|---:|
| Development R4 | 3,534 | 14.0–14.1 | 13.9–14.5 | 3.7 | 3,032 / 3,534 |
| Development R5 | 206 | 4.4–5.5 | 5.2–7.0 | 7.9 | 102 / 206 |
| Held-out R4 | 71 | 12.7–13.2 | 12.8–13.6 | 20.2 | 39 / 71 |
| Held-out R5 | 137 | 7.5–9.4 | 8.4–10.2 | 12.9 | 103 / 137 |

Rust served R4 and R5 on their respective endpoints using the 27-edition Publisher manifest. Local TermBox received the same input traffic at its configured `/fhir` endpoint. Its capability statement advertises FHIR 5.0.0 with both R4 and R5 Accept headers. Its local catalog and Publisher session support differ. It returned 145 HTTP 500s, and two R4 requests failed before an HTTP response. Its overall p95 measures requests including those errors. Both measured Rust builds returned 200 on 3,864 calls and a 4xx on the other 84. [Publisher timings and status ledgers](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/ig/scores.json)

The R4 development trace gives two comparisons restricted to HTTP 200 and the same validation decision. On 1,797 CodeSystem validations, selection p95 was 2.33–2.52 ms and TermBox was 2.96 ms. On 121 ValueSet validations, selection took 17.87–19.25 ms and TermBox took 8.43 ms. The check compares the true/false result; diagnostics and other fields may differ. On held-out R5, the 60 comparable ValueSet validations went the other way, 5.27–6.67 ms for selection and 9.04 ms for TermBox.

The largest trace also shows where to spend the next Publisher experiment. In the first selection run, the slowest 5% included 82 unfiltered expansions and 54 ValueSet validations. Those two operations accounted for 136 of 177 tail calls. Check shared selection and membership work on these captured requests alongside the multi-system search workload.

A request-level diagnostic on the corrected release isolates one architectural opportunity. Eleven of the 121 matched R4 ValueSet validations supplied an inline ValueSet and additional terminology resources. Those 11 had p95 **73.29 ms on Rust and 10.14 ms on TermBox**. The other 110 had p95 **12.37 and 6.20 ms**. Six of the seven Rust calls at or above the 121-call p95 carried 132–710 KB of definitions. Rust's timer inside validation measured only 0.025–0.411 ms on those six; it starts after the request catalog/view and ValueSet root are resolved. The unmeasured interval also includes HTTP processing and parsing. In four of those six, TermBox reported an unknown SNOMED code despite returning the same false decision.

Task 51 tests resolving request-local canonical/version visibility first and indexing only definitions the operation actually reaches. Preserve session isolation and prove that an inline override changing membership flips the answer, including through an imported ValueSet. Measure that variant on all four Publisher cohorts. A separate call spent 16.04 ms inside validation checking `SCALE_TYP = Doc` for LOINC code `11506-3`. That input can test direct property membership on a single code. [Request-level timing and query shapes](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/ig/validate-tail.md)

## Independent mixed answer checks

The original source-based checker flagged 33 of 168 Rust answers on both builds. The differences divide into three cases.

| Cases | What happened | Verdict |
|---|---|---|
| 22 paged expansions | The checker expected an integer total on every page. In all 22 the visible page satisfied the independent checks. Replaying the same queries with `count=0` returned the exact source total and zero rows on both Rust builds, 44 checks in total. | A total is optional on these positive-count requests. Preserve the strict count-only check. [FHIR R4 ValueSet expansion](https://hl7.org/fhir/R4/valueset-definitions.html#ValueSet.expansion.total) |
| 6 IPS ConceptMap translations | The map declares a CodeSystem URL for its source ValueSet. Both Rust builds and both FHIRsmith reference engines return a missing-scope 404. Local TermBox returns success with a target Coding containing a system and no code, although the source map declares the six inputs unmatched. | The Rust diagnostic accurately describes the unresolved scope. A successful translation to an identifiable code was unavailable. |
| 5 catalog searches | The Rust output adds `"exclude": null` to a ValueSet whose source contains no exclude clause. URL, version and include content still match. | An actual response serialization defect shared by both measured builds. |

The corrected release `133fbd2` passed all 168 mixed inputs and all 22 count-only follow-ups. Across all 32,787 published and generated inputs, it changed 768 FS01 responses. The 769 field removals all restore the package source, and no HTTP status changed. Two of the 3,948 Publisher responses changed in exactly the same way in R5 ValueSet searches. Every other normalized Publisher answer stayed identical. [Final release HTTP audit](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/combined/answers/REPORT.md)

The independent mixed facts check source-derived and reference-derived facts such as membership, display and bounds. Full Rust-to-Rust equality answers a separate question about regressions. Neither result establishes universal conformance.

## Official conformance and Rust tests

The current upstream suite contains 48 suites and 1,863 manifest entries, including 55 new NDC cases. We checked out the suite source at `73a3da851b2e` (committed 2026-11-19 at 01:55 UTC) and ran it separately for R4 and R5 on the original main executable, selection executable and corrected combined executable. Every individual case kept its result across the three builds. Duplicate test names were matched by occurrence within the suite. [Pinned upstream tests](https://github.com/HL7/fhir-tx-ecosystem-ig/tree/73a3da851b2e624d57b6d829cb0ddd3847bcf1d8/tests) · [Per-release audit](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/official-current/summary.json)

| Official case outcome | R4 | R5 |
|---|---:|---:|
| Pass | 1,495 | 1,496 |
| Fail | 269 | 269 |
| Runner error | 79 | 79 |
| Explicit skip | 9 | 8 |
| No entry in the runner report | 11 | 11 |

The 269 failures in each release include 115 ICD-11, 55 NDC and 27 OMOP cases. All 55 new NDC cases rely on the NDC database used by tx.fhir.org. The local catalog contains a fragment. Related-system and comparison suites account for 61 of the 79 runner errors. These failures remain open. The combined Rust source passed formatting checks and all 205 local Rust tests, including the licensed edition tests, with zero ignored. [Rust test output](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/combined/tests.log)

A complete local archive is in [the promotion run](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion). It includes the actual per-cell inputs, per-request measurements, response hashes, full spot-check bodies, manifests and software fingerprints. The [mixed HTTP runner](../tools/measure/replay_mixed.py) can replay another mix in the same format.
