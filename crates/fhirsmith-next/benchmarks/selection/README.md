# Task 48 — text and structural selection

The native selection kernel is `292daee`. The qualified source on `agenda/selection` is `c9ca408`, including the listed RxNorm eligibility repair `2b42b38` and native status projection repair `66321ec`. The independently measured `agenda/perf` control was `794cb16`. Both use the same imported databases and run with `--answer-reuse off`. The experiments address Part 3 B+E of AGENDA.

## What the prototype executes

A native, edition-local ID selection can hold an already evaluated set, a portable Roaring descendant posting, an intersection, a union, or a difference. A closure is copied from SQLite in encoded form and discarded with the request. Compound selections can probe the exact expression for any candidate ID. A covering seed estimates the cost of driving an intersection. A materialized set has an exact size. For intersections the smaller child's size is an upper bound, for unions the sum is an upper bound and can double-count, and a difference takes its left bound. Unknown costs stay in the existing provider path.

The word operator can read a small posting and test those IDs against the structural selection. When a word's posting is much larger than an enumerable seed, the same operator can probe the posting for each seed ID. A 30-code list therefore avoids expanding common words. A rare word avoids expanding a six-figure hierarchy or its ECL difference. Validation still checks required operands even for a query with no text match. On the pinned edition, Disease has 92,446 descendants in a 4,207-byte closure. The exact word posting for lissencephaly has 28 IDs in 80 bytes. Its 28 hits can probe the closure directly. Clinical finding is a more extreme case with 129,012 descendants encoded in 35 bytes. Large iteration can be interrupted. The implementation retains FHIRsmith's edition-wide 200th-word-count shortlist and ties in SNOMED text scoring, code-prefix matching, language resolution and precise designation scoring.

Membership decisions and rendering have distinct costs. The native list verifier consumes IDs without constructing an ordered native page. When a page needs ranking, the executor computes the true total and isolates the interval of scores intersecting the requested window. It loads tie-break keys only in that interval and sorts the winning window using the existing comparator. Count-only can skip projection and sorting. Exact total still requires exact membership, and all rows tied at a boundary may require comparison. Both expansion-order modes retain the same text comparator.

| Surface | Implemented boundary |
|---|---|
| ECL | Hierarchy operands inside AND, OR and MINUS compile to the same per-edition tree. Graph projections, attribute cardinalities, reference sets and same-description filters use the original evaluator and may materialize a set. |
| Generic VCL | This codebase has no general VCL front end. A provider can expose a materialized result as a leaf today. Efficient arbitrary multi-hop query planning remains a separate experiment. |
| Text and regex | Expansion text intersects the selection in the search operator. Arbitrary boolean text operands remain an experiment. Regex and ECL description predicates preserve their own exact semantics. |
| Lists and layered names | Inline and installed lists keep their authored order, annotations, invalid-code diagnostics and original resource identity. The planner sees edition-local IDs for native matching. Explicit displays and overlay-specific names are still verified by their existing paths. The change adds no per-ValueSet import index or retained answer. |
| Several systems and scoped excludes | Nodes own one edition's IDs. The composition layer still merges includes in effective order, de-duplicates and applies compose exclusions in their own system/version. In the exclusion specimen the include benefits from the new native scope, then the existing outer membership check subtracts the excluded branch. The ECL MINUS specimen performs subtraction inside the new tree. |
| Open or procedural providers | Closed finite sources can supply enumerable IDs. Other providers keep their count/closure/unsupported behavior through the established provider boundary. |

## HTTP correctness

Protected, version-pinned inputs use International SNOMED 20260701 and LOINC 2.82. Twelve inline R4 request shapes cover a 30-code list, empty and nonempty 30,000-code list searches, broad/rare/numeric/two-word/language hierarchy queries, ECL difference and refinement, a two-system expansion, and a scoped compose exclusion. Each engine returned a full page (count 1,000), the first five rows, the next five rows, and a count-only result. Every full result fit on its requested page.

Both order modes of the final Rust build agree with **both** FHIRsmith built-in `1084d1eb` and SQLite-v2 `2e898cf8` on the complete ordered identities (system/version/code), HTTP status, total and offset in **48/48** requests. The full 30,000-list positive control returned 71 concepts. The negative control returned zero. The final Rust candidate and Rust control returned identical complete response bodies after ignoring generated expansion timestamp and identifier in all 48 windows per mode. The four-window comparisons covered 2,583 returned row appearances per engine. The two JS implementations returned identical complete `contains` rows in all 48.

Complete Rust `contains` objects agree with both JS engines in 43/48 requests. All discrepancies are SNOMED display strings, also present on the perf control. Six differ in full ECL MINUS, one in full exclude and again in its second page, fifteen in full multiword hierarchy, and one in full two-system. Each of the 24 row comparisons was checked against the imported concept display for plain English or the active GB preferred synonym for en-GB. Rust selects the expected 24/24 under the project's adjudicated #407 dialect rule. Full expansion resource identity/timestamp fields vary by server.

TermBox `0.10.1-SNAPSHOT` returned a different full member set in seven of the twelve anchors, including both ECL specimens, both positive list sizes, the scoped exclude, the two-system specimen, and the common hierarchy. It omitted total on every full request. TermBox latency can still be used as a target where the answers differ. A fast empty ECL response cannot establish equivalent execution.

| Full inline request | Rust and each FHIRsmith engine, rows | TermBox rows |
|---|---:|---:|
| 30 listed codes, common word | 7 | 30 |
| 30,000 listed codes, two-word negative control | 0 | 0 |
| 30,000 listed codes, potassium | 71 | 87 |
| Broad hierarchy, rare word | 28 | 28 |
| Broad hierarchy, common word | 461 | 460 |
| Hierarchy, numeric prefix | 1 | 1 |
| Hierarchy, two words | 380 | 380 |
| Hierarchy, French request | 982 | 982 |
| ECL difference | 257 | 0 |
| ECL attribute refinement | 29 | 0 |
| Two systems | 241 | 83 |
| Scoped compose exclusion | 28 | 17 |

The protected fallback controls exercise a two-attribute ECL projection (one row, 386725007, Body temperature), a same-designation term/language/typeId filter (112 rows), unknown ECL code, and unknown compose is-a code. For the last case Rust returns HTTP 422 and an invalid-code error. JS can return HTTP 200 with zero rows and a contained invalid-code warning. The official `simple-expand-isa-invalid` admits both outcomes. Durable tests cover this distinction on the Rust side, count-only and past-end pages, and slicing inside a 200-concept score tie.

## RxNorm correctness repairs

A generated EX04 case exposed two independent defects on the historical VSAC definition `1.3.6.1.4.1.6997.4.1.2.234.999.3.2` and RxNorm 03022026. With `filter=rele`, the original Rust control returned 371 members and the reference returned 373. Explicit codes 895977 and 895980 have English synonyms containing “Extended Release.” The edition's discoverable word index omits archive-only concepts when a SUPPRESS property exists. The repair uses the normal indexed search for covered members and verifies the designations of uncovered listed codes. Whole-system discovery retains its original eligibility rules. Tests include a word-sidecar-backed edition and an index-free edition.

The original Rust expansion also serialized the generic status `inactive` for retired native RxNorm rows. FHIRsmith's built-in provider and SQLite-v2 provider distinguish an inactive concept with a source atom (`obsolete`) from an archive-only concept (`archived`). The status repair checks source-atom presence for each chunk of inactive RxNorm rows with one prepared SQL statement. The indexed query plan uses the concept-code index and the concept-literal primary key. Active rows and other systems bypass this operation.

Combined binary SHA256 `8a2138cb478b9e08d7920aabab3758799966c6350b314ad6cd9bd5bb8d7d4bf3` matches all 373 complete ordered `contains` objects in the local SQLite-v2 reference, including 168 obsolete and 40 archived rows. It also matches the first 100, the 20-row page at offset 350, count-only, and all 165 active rows with or without row retrieval. The durable R4/R5 regression requests both plain and detailed projections with explicit `status`. Both order modes of this binary were separately rechecked on all 48 anchors, 16 fallback sentinel windows and 120 timing-set inputs. After removing generated identifiers and timestamps, every response in those 184 requests per mode is identical to the timed build.

## Latency by selection shape

These are end-to-end serial HTTP p95s in milliseconds, nearest rank, 20 different terms per family per engine. Each request supplies an inline ValueSet and asks for the first five rows. Both Rust order modes used the same pinned editions with answer reuse disabled. Timings were taken under the shared measurement lock. An unrelated VM sometimes occupied several cores on the host. Results describe warm immutable source data and genuinely different requests. They do not measure cold disk startup or 50 concurrent clients.

| Selection family | Rust perf off | Rust design off | Rust perf on | Rust design on | JS built-in | JS SQLite | Local TermBox | TermBox pages identical to Rust |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| ECL difference | 80.0 | 6.1 | 132.5 | 4.4 | 67.6 | 203.3 | 20.1 | 0/20 |
| Scoped compose exclude | 54.3 | 8.3 | 113.1 | 8.0 | 44.7 | 124.3 | 88.9 | 0/20 |
| Large hierarchy, rare word | 53.9 | 3.2 | 80.2 | 3.5 | 25.0 | 78.6 | 26.7 | 1/20 |
| 30 listed codes | 6.3 | 2.8 | 10.6 | 2.1 | 7.4 | 5.0 | 23.2 | 10/20 |
| 30,000 listed codes | 322.9 | 135.3 | 813.1 | 206.7 | 4,826.2 | 2,646.8 | 8,200.6 | 0/20 |
| Two systems | 129.6 | 26.5 | 111.3 | 25.0 | 382.7 | 121.3 | 22.3 | 0/20 |

The timed Rust build was `292daee`, binary SHA256 `c241edf9f28b0b512a59aa8d7e40f6f86186864538a4e84b1157c755c41bcde8`. The two-system serial p95 is still above the local TermBox target in both order modes. TermBox returned the same ordered five identities on 11/120 requests. It typically omitted the total, so a lower latency is a target comparison only. Each Rust order mode matches both JS engines on all 120 HTTP statuses, ordered versioned identities, exact totals and offsets. Complete row objects match literally in 113/120. The remaining ten display occurrences all pass the source-checked English dialect rule. Timing requests checked the requested page and total. The 12 anchors separately verified full membership.

An initial pass saw default-order large-list p95 rise from 322.9 to 401.8 ms on the pre-cancellation-check prototype. In a two-pass check on the measured candidate each input was sent to both engines in alternating order. The second pass reversed input order. Each row below contains 20 inputs per arm. The default-order regression did not recur. The ordered result changes direction between passes, and the architecture still binds all 30,000 supplied codes.

| Paired 30k-list p50 / p95, ms | Perf off | Design off | Perf on | Design on |
|---|---:|---:|---:|---:|
| Pass 1 | 121.1 / 162.6 | 116.8 / 128.1 | 121.2 / 150.0 | 116.7 / 149.5 |
| Pass 2, reverse | 123.4 / 216.7 | 123.8 / 179.9 | 127.3 / 166.1 | 121.6 / 193.3 |

## Traffic reached by the design

The published Round 0 pool at `78bdffa` has 28,697 distinct wire requests across 20 benchmark cases. Request-to-code attribution assumes the pinned local catalog, the 0.24.0 VSAC package and Rust answer reuse off. Each distinct wire counts once, independent of k6's sampling weight.

| Family | Distinct eligible wires | New work exercised |
|---|---:|---|
| EX03 | 282 | Unrestricted native ranked window across 141 terms and two page sizes |
| EX07 | 1,702 | Per-system unrestricted ranked windows before the outer page merge |
| EX08 | 1,920 | Hierarchy plus coded-property scope and native ranked window |
| EX04 | 36 of 116 | LOINC/RxNorm list membership without the native ranking pass. A further 50 text-filtered SNOMED wires retain the special listed-name verifier and already used the pending perf posting probe. The other 30 have no text. |
| Other sixteen cases | 0 | No operation-level expansion text |

This yields 3,940/28,697 wires that can enter substantive new operators. Eligibility does not establish a speedup for any published case or a change in the suite-wide p95. The protected 120-query series below is a separate distribution.

The originating HTTP requests were joined to all executed `ig-base-{development,evaluation}/{r4,r5}` ledgers of `runs/tx055-integration`. All 271 expansions omit operation-level text. The other 3,677 requests are different operations. Direct reach is **0/3,948**. The R4 development split had 223 expansions / 3,534 executed calls, R5 development 25/206, R4 evaluation 20/71, and R5 evaluation 3/137. The 3,741-line R4 development regression ledger includes 207 skipped records in addition to those 3,534 executed calls.

The coordinator ran the combined binary `8a2138` against the full 27-edition catalog. The official manifest lists 1,808 entries per release. R4 reported 1,788 individual outcomes (1,492 passes, 217 failures, 79 runner errors) and R5 1,789 (1,493 passes, 217 failures, 79 runner errors). Zero individual statuses changed against the perf control. None of the 3,741 R4 or 206 R5 Publisher source labels changed. R4 retains 207 skipped records and 62 responses classified as Rust errors. R5 retains six responses classified as Rust errors. The outcome ledgers are in `agenda-selection-controls/official/selection-combined-vs-after.json`.

The coordinator also reissued the twelve response windows for EX04 cases 850, 1193 and 1388 against the combined binary and both JS reference engines. All twelve match on complete ordered row objects, offset and total. The saved comparison is `agenda-selection-controls/corrected-rx/selection-8a2138/comparison.json`.

## Decision and next experiments

Keep the native probe and bounded ranking kernel on its experiment branch until a correctness-qualified 50-client comparison on actual EX03/04/07/08 traffic. Run the rest of the 20 published families and the mixed distribution before promoting it. A matched serial 20-term series establishes the mechanism and narrows the candidates for that gate. It cannot predict the pooled p95.

1. For two-system search, measure time in each edition's candidate verification, boundary ties, merging and projection. Keep the original include order and all eligibility rules. Use the returned rows and exact totals as gates at several offsets.
2. For large lists, measure parsing and binding separately from name matching. Compare a request-local ordinal vector plus annotation side table with the existing row-based pipeline. Preserve unknown-code warnings, duplicates, declared order, authored displays and inline inputs. The two balanced passes leave the p95 win for this operation unresolved.
3. Extend the physical selection interface to compose exclusions and imports when edition binding, diagnostics and openness have been established. Evaluate bitmap AND/OR/MINUS on native properties alongside selective two- and three-hop ECL paths. Keep exact description/regex verification. Time the extra compile cost on tiny inputs.
4. Treat the IG Publisher tail independently. Its measured path is inline definition resolution and projecting many returned rows without search text. Compare streaming ordered candidates and batched/columnar projection against all four Publisher splits, including the 1,000-row requests, with exact response checks.

## Reproduction

The executable, emitted JSON, SHA256s, full HTTP responses, diagnostic and locked timing ledgers are under `../.agent-scratch/fhirsmith-next/runs/agenda-selection-design/`. External controls and their pinned endpoint provenance are under sibling `agenda-selection-controls/`. The scratch directory contains protected data and is excluded from git. Every Rust answer-reuse layer was disabled at startup. Both binaries read the same immutable source facts.

```sh
cargo test --release --lib
cargo test --release --test editions inline_text_expansion_preserves -- --ignored
FHIRSMITH_EDITION_DIR="$EDITION_DIR" cargo test --release --test editions rxnorm_expansion_projects -- --ignored
FHIRSMITH_EDITION_DIR="$EDITION_DIR" cargo test --release --test editions listed_inactive_rxnorm -- --ignored
python3 benchmarks/selection/fixtures.py "$LOINC_DB" "$RUN/fixtures" --sct-version http://snomed.info/sct/900000000000207008/version/20260701
python3 benchmarks/selection/replay.py "$RUN/fixtures" "$FHIR_BASE" "$RUN/engine"
python3 benchmarks/selection/compare.py "$RUN/reference" "$RUN/engine" --fixtures "$RUN/fixtures" --sct-db "$SNOMED_DB"
```

For the paired large-list experiment, pass both Rust endpoint URLs in each order mode to `paired.py` under the same lock. The fixture generator also accepts `--timing` (120 distinct terms) or `--sentinels`. Replay the timing inputs with `replay.py --timing` under `flock ../.agent-scratch/MEASURE.lock`. Set `FHIRSMITH_EXPANSION_ORDER=on` or `off` before starting Rust. `coverage.py` takes the prior compound experiment directory, the originating IG calls directory, and the unpacked historical VSAC package directory. It checks that every executed Publisher expansion was joined.

The qualified executable is `agenda-selection-design/selection-qualified`. The complete RxNorm response bodies are under `qualified-850/`. Final fixture and sentinel captures are in `qual-{on,off}-{fixtures,sentinels}`, and the correctness reruns of the 120 timing inputs are in `qual-{on,off}-check120`. Timed `292daee` ledgers use `proto-{on,off}-final-timing`. The comparators fail on unresolved differences and accept only source-verified English-dialect display changes when explicitly given the reference edition and original requests.

The FTS5 candidate-source experiment compares exact concept-ID sets and timings on published SNOMED search terms and three selection sizes. [Replay the FTS5 comparison](fts5-candidates.md)
