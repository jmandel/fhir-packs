# Task 56: `main` against FHIRsmith built-in, FHIRsmith sqlite-v2 and TermBox

Run 2026-11-19, 19:01-19:35, one machine (Ryzen 5 3600, 6 cores / 12 threads, 62 GiB, Linux 7.1.3).
Rules and case list were committed before the first timed request (`benchmarks/task56/RULES.md`, commit `1a4c9d3`)
and were not changed afterwards. This replaces the provisional tables in `benchmarks/measured-round0.md`.

Times are milliseconds per request as seen by the client, median over the same requests on every server,
given as the lowest-highest of three repeats (each repeat a fresh server start). Two ranges that overlap are a tie.

## Summary

Requests whose oracle answer has content ("full"), published pools, one client, first use after start:

| case | what | Rust (reuse off) | FHIRsmith built-in | FHIRsmith sqlite-v2 | TermBox |
|---|---|---|---|---|---|
| LK01 | SNOMED lookup | 0.60-0.68 | 0.61-0.91 (tie) | 0.79-0.90 | 3.4-4.2 |
| LK02 | LOINC lookup | 0.65-0.68 | 1.08-1.16 | 0.69-0.73 | 2.9-3.4 |
| LK04 | RxNorm lookup | 0.38-0.46 | 29-43 | 0.38-0.46 (tie) | answers differ (33 of 100 displays) |
| VC01 | SNOMED validate | 0.38-0.54 | 0.47-0.49 (tie) | 0.46-0.50 (tie) | 1.8-2.4 |
| VC02 | validate with display | 0.53-0.59 | 0.42-0.44 (Rust slower) | 0.45-0.51 (Rust slower) | 1.6-2.3 |
| VC03 | validate in is-a set | 0.47-0.60 | 1.64-1.69 | 0.47-0.51 (tie) | 2.0-2.6 |
| SS01 | subsumes | 0.23-0.24 | 0.32-0.37 | 0.32-0.37 | 1.2-1.7 |
| CM01 | implicit SNOMED map | 0.22-0.23 | 2.7-3.6 | 0.64-0.68 | 0.92-1.10 |
| CM02 | concept map translate | 0.19-0.22 | 0.47-0.53 | 0.45-0.46 | 1.0-1.2 |
| EX01 | is-a expansion page | 3.7-3.9 (order on) | 33 | 4.9-5.1 | answers differ (100 of 100) |
| EX03 | SNOMED text search | 3.6-4.2 | 8.8-9.2 | 11.7-12.1 | answers differ (100 of 100) |
| EX04 | VSAC value set expansion | 16.5-18.7 | 275-280 | 212-254 | answers differ (19 of 19) |
| EX05 | SNOMED attribute filter | 0.84-0.96 (order on) | 395-405 | answers differ (2 of 80) | answers differ (80 of 80) |
| EX07 | text search over 2-3 systems | 6.1-7.0 | 46-53 | 16.7-17.2 | answers differ (100 of 100) |
| EX08 | attribute filter + text | 2.4-2.5 | 15.9-16.5 | 7.5-7.6 | answers differ (100 of 100) |
| FS01 | resource search | answers differ (Rust 5 of 88) | | | |
| EX02 | descendent-of / generalizes | answers differ (Rust 46 of 100) | | | |
| EX06 | RxNorm property filters | answers differ (Rust 18 of 19) | | | |

Counted over all 19 cases that have full answers (LK05 is all 404s and is in the error table):

| | Rust faster | tie | Rust slower | answers differ |
|---|---|---|---|---|
| vs FHIRsmith built-in, published, 1 client first use | 13 | 2 | 1 | 3 |
| vs FHIRsmith built-in, generated, 1 client first use | 11 | 1 | 4 | 3 |
| vs FHIRsmith built-in, 8 clients (published / generated) | 15 / 15 | 0 / 0 | 0 / 0 | 4 / 4 |
| vs sqlite-v2, published, 1 client first use | 11 | 3 | 1 | 4 |
| vs sqlite-v2, generated, 1 client first use | 9 | 2 | 4 | 4 |
| vs sqlite-v2, 8 clients (published / generated) | 16 / 14 | 0 / 0 | 0 / 0 | 3 / 5 |
| vs TermBox, published (all three passes) | 8 | 0 | 0 | 11 |
| vs TermBox, generated (all three passes) | 7 | 0 | 0 | 12 |

Where Rust loses or ties:

- With one client, a SNOMED validate takes 0.5-0.7 ms on Rust and 0.4-0.5 ms on both FHIRsmith engines
  (VC02 on both pool sets; VC01 and VC03 on the generated pools). A SNOMED lookup from the generated pool takes
  0.53-0.58 ms on Rust and 0.47-0.51 ms on FHIRsmith built-in; a LOINC lookup takes 0.77-0.84 ms on Rust and
  0.46-0.51 ms on sqlite-v2. These gaps are 0.1-0.3 ms, and the driver itself costs about 0.1 ms per request.
- On the repeat pass with reuse off, Rust is also slower than one or both FHIRsmith engines on LK01 and LK02
  (0.70-0.72 ms against 0.44-0.56 ms for a repeated SNOMED lookup, generated pool). With answer reuse on, the
  repeated lookup takes 0.11-0.19 ms.
- Ties on first use: with FHIRsmith built-in LK01 and VC01 (published) and SS01 (generated); with sqlite-v2 LK04,
  VC01, VC03 (published) and LK01, LK04 (generated).
- With 8 clients Rust is faster than both FHIRsmith engines on every case where answers agree. SNOMED and LOINC
  lookups, validates and subsumes: 1.3x-3.3x (a SNOMED lookup takes 1.2-1.9 ms on Rust, 2.0-3.1 ms on built-in,
  3.0-3.9 ms on sqlite-v2). Expansions: 8x-64x against built-in and 2x-55x against sqlite-v2 (a text search over
  2-3 systems takes 14-16 ms on Rust, 363-458 ms on built-in, 161-189 ms on sqlite-v2). An attribute-filter
  expansion (EX05) takes 1.5-2.9 ms on Rust and 0.9-1.7 s on built-in.
- TermBox: Rust is 1.4x-6x faster on the 7-8 cases where TermBox's answers match the oracle; no timing claim is
  made on the other 11-12.

Answer reuse (second Rust column) changes only the repeat pass: lookups and searches drop to 0.1-0.2 ms,
a repeated SNOMED text search from 3.8-4.0 ms to 0.43-0.64 ms, a repeated VSAC expansion from 20-24 ms to
0.68-0.76 ms. Validates, subsumes, translates and is-a pages are unchanged. On first use the reuse-on and
reuse-off ranges overlap almost everywhere.

Slow requests, concretely (requests with full answers): under 8 clients FHIRsmith built-in took up to 20 s on
single VSAC expansions (two requests hit the 20 s timeout) and up to 13 s on attribute-filter expansions;
sqlite-v2 took up to 17 s on a VSAC expansion and 5.6 s on a multi-system text search. Rust's slowest request
was a multi-system text search from the generated pool at 0.5-0.8 s (9 to 36 of 300 such requests take over
ten times the 2 ms median); its slowest VSAC expansion took 165 ms. TermBox's slowest was 1.65 s. With 8 clients
on published VC02, about 15 of 300 validates took 55-62 ms on Rust and on both FHIRsmith engines alike.

## Answer differences found (oracle: FHIRsmith built-in d07b3133)

All reproduced by hand after the run; `R` is the Rust base (`http://127.0.0.1:19881/r4`), `J` FHIRsmith built-in.

1. `generalizes` includes the concept itself on Rust, not on FHIRsmith (both engines). Every `generalizes` request
   in EX02 differs (35 of 100 published, 43 of 100 generated); no `descendent-of` request differs with order on. Rust returns total 9 including 125419008; FHIRsmith total 8 without it.

       curl -s -X POST "$R/ValueSet/\$expand" -H 'Content-Type: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"concept","op":"generalizes","value":"125419008"}]}]}}},{"name":"count","valueInteger":20}]}'

2. RxNorm property-filter pages hold different rows (EX06, 18 of 19 published, 20-23 of 100 generated), with the
   FHIRsmith-order setting on or off. Totals agree (25); FHIRsmith's page starts 2178272, 2387531, 2675759, 316072;
   Rust's starts 316072, 316073, 316074. sqlite-v2 differs from built-in on the same requests.

       curl -s -X POST "$R/ValueSet/\$expand" -H 'Content-Type: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[{"system":"http://www.nlm.nih.gov/research/umls/rxnorm","filter":[{"property":"TTY","op":"=","value":"SCDC"},{"property":"has_ingredient","op":"=","value":"CUI:5640"}]}]}}},{"name":"count","valueInteger":10}]}'

3. Search by `url` (FS01, 5-7 of 88-92 published, 5-13 of 100 generated). FHIRsmith built-in returns the same
   url and version twice for some r4.core value sets (total 2, Rust 1), matches by prefix (`...1267.3` also returns
   `...1267.31`), and lists 1974 code systems where Rust lists 1980 (Rust's first page starts with
   `http://hl7.org/fhir/FHIR-version`, which FHIRsmith's does not have). sqlite-v2 agrees with built-in.

       curl -s "$R/ValueSet?url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fresource-aggregation-mode&_count=10"
       curl -s "$R/ValueSet?url=http%3A%2F%2Fcts.nlm.nih.gov%2Ffhir%2FValueSet%2F2.16.840.1.113762.1.4.1267.3&_count=34"
       curl -s "$R/CodeSystem?_count=20&_summary=true"

4. One VSAC text-filter expansion: FHIRsmith built-in returns 21 codes, Rust and sqlite-v2 return 19
   (61715008 and 91867008 missing).

       curl -s "$R/ValueSet/\$expand?url=http%3A%2F%2Fcts.nlm.nih.gov%2Ffhir%2FValueSet%2F2.16.840.1.113883.3.464.1003.199.11.1100&filter=co&count=1000"

5. With `FHIRSMITH_EXPANSION_ORDER=off` (the default) truncated pages of is-a, descendent-of and attribute-filter
   expansions hold different members from FHIRsmith's: EX01 82-87 of 100 published and 28-33 generated, EX05 4-8
   of 100 published and 2-5 generated, and the `descendent-of` requests in EX02. With the setting on, EX01 and EX05 match on every request; it costs 0.2-0.6 ms per
   EX01 page (3.0-3.5 ms off, 3.7-3.9 ms on).
6. sqlite-v2 differs from built-in on truncated pages of EX02 (13-19 of 100 published), EX05 (1-4 of 100) and EX06.
7. TermBox: no `expansion.total` on inline-compose expansions (EX01, EX02, EX04-06, EX08), different rows or row
   counts on text searches (EX03, EX07), different displays for RxNorm (33-34 of 100: `AtroPen 0.25 MG in 0.3 ML
   Auto-Injector` where FHIRsmith has `0.3 ML atropine sulfate 0.833 MG/ML Auto-Injector [Atropen]`), no display
   for some small code systems, `result` true where the oracle says false and 200 where it says 404 on
   `$translate` (CM02), and extra versions in search results. Details per case in the answer-check table.

## Configurations

| server | version | how it runs |
|---|---|---|
| Rust | `main` 2d36b83, `cargo build --release --locked`, rustc 1.100.0, binary sha256 e5474c0f... | `taskset -c 0-2,6-8 server --manifest ... --answer-reuse off|on`, `FHIRSMITH_EXPANSION_ORDER=off|on`; system allocator (no jemalloc preload, unlike earlier runs), as `DEPLOYMENT.md` describes |
| FHIRsmith built-in | `main` d07b3133 (v1.0.6), node v24.16.0 | `NODE_ENV=production node --expose-gc server.js`, one process, as the project's Docker image starts it; `cacheTimeout` 30, `expansionCacheSize` 1000, `expansionCacheMemoryThreshold` 0 as in the upstream benchmark's FHIRsmith config; expansion limits at code defaults (the benchmark's values do not start) |
| FHIRsmith sqlite-v2 | branch engine-1118 2e898cf8 (unreleased), node v24.16.0 | same, with `implementations: sqlite-v2`; reads the same edition files as Rust |
| TermBox | `healthsamurai/termbox:0.10.1-SNAPSHOT` (image 830beb155950), JDK 25.0.3, postgres 18 | Docker compose, both containers `cpuset 0-2,6-8`, TermBox `mem_limit 20g`, postgres `shared_buffers 16GB`, no `JAVA_OPTS`; development licence |

Catalog on all four: SNOMED International 20260701, LOINC 2.82, RxNorm 03022026, hl7.fhir.r4.core 4.0.1,
hl7.terminology 7.0.1, hl7.fhir.us.core 6.1.0, hl7.fhir.uv.ips 1.1.0 and 2.0.0, us.cdc.phinvads 0.12.0,
us.nlm.vsac 0.24.0. One server at a time. Driver: Python `http.client`, kept-alive connections, pinned to CPUs
3-5,9-11. Files: `benchmarks/task56/config/`.

Inputs held: the lists name 448 distinct canonicals (172 code systems, 198 value sets, 78 concept maps); a
search by `url` found every one on every server, so no request and no server was dropped for missing inputs.
The oracle answered all 7,754 requests; none were dropped. The final lists with oracle answers:
sha256 `e69be23dfa314b7120ae070848f364ed476df052f67cd58c465f68ddb8c399a1`.

## Excluded, and not run

- SNOMED US and UK editions: removed from Rust and FHIRsmith because TermBox does not hold them. Nothing here
  says anything about multi-edition SNOMED.
- LK05 has no request with a full answer (all are unknown codes, 404); it is timed in the error table only.
- Not a load test: one client and 8 clients, 100 requests per list, no throughput figure and no 50-client run.
  The earlier 50-client numbers are not confirmed or refuted by this run.
- The machine was not idle: an unrelated process used about 0.8 of a core, not pinned, throughout
  (load average 1.8-3.0). All servers saw it; sub-millisecond gaps should be read with that in mind.
- "First use" means first after a server start; the operating system's file cache was warm for every server.
- Startup time is process start to first 200 on `/metadata` with content already imported or indexed; import
  time is not measured. TermBox memory is the two containers' cgroup figures, and postgres's includes page cache.
- Version pins in requests (for example `version=4.0.1`) were not probed separately; a wrong version would show
  as an answer difference.
- FHIRsmith's cluster mode, R5 endpoints, and TermBox with a larger heap were not run. tx.fhir.org's actual
  production settings are not known beyond the Docker image's start command.
- The oracle is FHIRsmith built-in, so built-in can only "differ" by being unstable; it did so twice (two
  timeouts under 8 clients on EX04).
- Published EX04 has only 116 distinct requests and EX06 only 39, so their lists are 58 and 19 long. FHIRsmith
  built-in completed 19 of 58 EX04 requests in the 20 s first-use pass; the comparison is over those 19.

## Re-run

    S=~/hobby/.agent-scratch/fhirsmith-next/runs/task56        # scratch: scripts/, server-main, js-main/, manifest-shared.json
    node tools/enumerate_round0_requests.mjs ...                # -> $S/enum/{published,generated}.ndjson (generated pools: seed task56-2026-11-19)
    python3 benchmarks/task56/build_lists.py $S/enum $S/lists.json   # same as benchmarks/task56/lists.json.gz
    python3 benchmarks/task56/preflight.py $S/lists.json $S/preflight.json rust=... js-builtin=... js-sqlite-v2=... termbox=...
    $S/scripts/start-js.sh builtin 19882 && python3 benchmarks/task56/run.py oracle http://127.0.0.1:19882/r4 $S/lists.json $S/final.json
    python3 benchmarks/task56/matrix.py $S $S/final.json      # 3 repeats, about 35 minutes
    python3 benchmarks/task56/analyze.py $S $S/final.json     # the tables below

## Full tables

Columns: `rust-off` reuse off, order off (reference); `rust-on` reuse on; `rust-ord` reuse off, FHIRsmith order on.
`n` is requests compared of requests in the class. A verdict marked "with rust-ord" uses the order-on server
because order-off differs only in which members a truncated page holds.

### published pools, first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox | Rust vs js-builtin | Rust vs js-sqlite-v2 | Rust vs termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| LK01 | 100 of 100 | 0.60-0.68 | 0.42-0.67 | 0.51-0.65 | 0.61-0.91 | 0.79-0.90 | 3.41-4.19 | tie | Rust faster 1.3x | Rust faster 6.0x |
| LK02 | 100 of 100 | 0.65-0.68 | 0.63-0.73 | 0.68-0.92 | 1.08-1.16 | 0.69-0.73 | 2.88-3.42 | Rust faster 1.7x | Rust faster 1.1x | Rust faster 4.7x |
| LK03 | 100 of 100 | 0.20-0.22 | 0.19-0.21 | 0.17-0.22 | 0.35-0.43 | 0.43-0.49 | 2.19-2.35 | Rust faster 1.9x | Rust faster 2.2x | answers differ (termbox 1 of 100) |
| LK04 | 100 of 100 | 0.38-0.46 | 0.32-0.45 | 0.42-0.47 | 28.9-42.8 | 0.38-0.46 | 1.51-2.25 | Rust faster 85.0x | tie | answers differ (termbox 33 of 100) |
| LK05 | 0 | no request with a full answer |
| VC01 | 100 of 100 | 0.38-0.54 | 0.45-0.58 | 0.52-0.57 | 0.47-0.49 | 0.46-0.50 | 1.84-2.42 | tie | tie | Rust faster 4.6x |
| VC02 | 100 of 100 | 0.53-0.59 | 0.49-0.58 | 0.56-0.63 | 0.42-0.44 | 0.45-0.51 | 1.63-2.28 | Rust slower 1.3x | Rust slower 1.2x | Rust faster 3.5x |
| VC03 | 100 of 100 | 0.47-0.60 | 0.60-0.69 | 0.41-0.66 | 1.64-1.69 | 0.47-0.51 | 2.03-2.59 | Rust faster 3.1x | tie | Rust faster 4.3x |
| SS01 | 100 of 100 | 0.23-0.24 | 0.21-0.27 | 0.20-0.28 | 0.32-0.37 | 0.32-0.37 | 1.22-1.66 | Rust faster 1.5x | Rust faster 1.5x | Rust faster 6.2x |
| CM01 | 98 of 98 | 0.22-0.23 | 0.18-0.26 | 0.21-0.25 | 2.74-3.60 | 0.64-0.68 | 0.92-1.10 | Rust faster 14.1x | Rust faster 2.9x | Rust faster 4.5x |
| CM02 | 85 of 85 | 0.19-0.22 | 0.19-0.23 | 0.20-0.21 | 0.47-0.53 | 0.45-0.46 | 1.01-1.20 | Rust faster 2.5x | Rust faster 2.3x | Rust faster 5.5x |
| FS01 | 88 of 88 | 0.21-0.25 | 0.24-0.27 | 0.22-0.24 | 5.04-5.40 | 2.99-3.07 | 1.21-1.40 | answers differ (rust-off 5 of 88) | answers differ (rust-off 5 of 88) | answers differ (rust-off 5 of 88; termbox 27 of 88) |
| EX01 | 100 of 100 | 3.04-3.47 | 3.11-3.42 | 3.69-3.87 | 33.0-33.2 | 4.88-5.13 | 34.9-44.2 | Rust faster 8.7x [with rust-ord; rust-off: answers differ (rust-off 82 of 100)] | Rust faster 1.3x [with rust-ord; rust-off: answers differ (rust-off 82 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 82 of 100; termbox 100 of 100)] |
| EX02 | 100 of 100 | 0.74-0.81 | 0.58-0.71 | 0.76-0.81 | 5.28-5.64 | 0.86-0.88 | 7.04-8.15 | answers differ (rust-off 46 of 100) | answers differ (rust-off 46 of 100; js-sqlite-v2 19 of 100) | answers differ (rust-off 46 of 100; termbox 98 of 100) |
| EX03 | 100 of 100 | 3.59-4.16 | 3.37-4.20 | 3.66-3.86 | 8.77-9.18 | 11.7-12.1 | 14.1-23.6 | Rust faster 2.3x | Rust faster 3.1x | answers differ (termbox 100 of 100) |
| EX04 | 19 of 58 | 16.5-18.7 | 13.3-14.6 | 14.5-16.0 | 275-280 | 212-254 | 19.9-34.2 | Rust faster 15.8x | Rust faster 13.3x | answers differ (termbox 19 of 19) |
| EX05 | 80 of 99 | 0.79-0.98 | 0.61-0.76 | 0.84-0.96 | 395-405 | 0.82-0.87 | 6.91-8.42 | Rust faster 444.2x [with rust-ord; rust-off: answers differ (rust-off 5 of 80)] | answers differ (js-sqlite-v2 2 of 80) [with rust-ord; rust-off: answers differ (rust-off 5 of 80; js-sqlite-v2 2 of 80)] | answers differ (termbox 80 of 80) [with rust-ord; rust-off: answers differ (rust-off 5 of 80; termbox 80 of 80)] |
| EX06 | 19 of 19 | 0.81-1.25 | 0.72-0.95 | 1.12-1.22 | 259-289 | 1.23-1.27 | 5.08-7.97 | answers differ (rust-off 18 of 19) | answers differ (rust-off 18 of 19; js-sqlite-v2 18 of 19) | answers differ (rust-off 18 of 19; termbox 19 of 19) |
| EX07 | 100 of 100 | 6.08-6.99 | 6.21-6.42 | 6.14-6.84 | 46.3-53.2 | 16.7-17.2 | 17.5-31.0 | Rust faster 7.6x | Rust faster 2.6x | answers differ (termbox 100 of 100) |
| EX08 | 100 of 100 | 2.35-2.48 | 1.71-1.84 | 2.12-2.33 | 15.9-16.5 | 7.51-7.56 | 8.28-9.50 | Rust faster 6.7x | Rust faster 3.1x | answers differ (termbox 100 of 100) |

### published pools, repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox | Rust vs js-builtin | Rust vs js-sqlite-v2 | Rust vs termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| LK01 | 100 of 100 | 0.46-0.67 | 0.11-0.15 | 0.56-0.65 | 0.54-0.55 | 0.61-0.66 | 2.25-2.73 | tie | tie | Rust faster 4.4x |
| LK02 | 100 of 100 | 0.83-1.02 | 0.11-0.18 | 0.99-1.02 | 0.86-0.89 | 0.61-0.68 | 2.04-2.21 | tie | Rust slower 1.4x | Rust faster 2.3x |
| LK03 | 100 of 100 | 0.18-0.25 | 0.10-0.12 | 0.20-0.26 | 0.33-0.41 | 0.44-0.45 | 1.89-2.30 | Rust faster 1.7x | Rust faster 2.0x | answers differ (termbox 1 of 100) |
| LK04 | 100 of 100 | 0.40-0.47 | 0.12-0.16 | 0.40-0.47 | 30.9-40.2 | 0.42-0.44 | 1.57-1.68 | Rust faster 81.8x | tie | answers differ (termbox 33 of 100) |
| LK05 | 0 | no request with a full answer |
| VC01 | 100 of 100 | 0.34-0.57 | 0.55-0.58 | 0.52-0.57 | 0.44-0.50 | 0.50-0.51 | 1.74-2.14 | tie | tie | Rust faster 4.3x |
| VC02 | 100 of 100 | 0.57-0.61 | 0.56-0.59 | 0.56-0.61 | 0.44-0.49 | 0.41-0.50 | 1.45-1.67 | Rust slower 1.3x | Rust slower 1.3x | Rust faster 2.6x |
| VC03 | 100 of 100 | 0.62-0.69 | 0.63-0.68 | 0.51-0.65 | 1.66-1.70 | 0.49-0.54 | 1.76-2.09 | Rust faster 2.6x | Rust slower 1.3x | Rust faster 2.9x |
| SS01 | 100 of 100 | 0.25-0.29 | 0.25-0.28 | 0.24-0.31 | 0.36-0.37 | 0.32-0.39 | 1.19-1.43 | Rust faster 1.3x | Rust faster 1.3x | Rust faster 4.8x |
| CM01 | 98 of 98 | 0.22-0.25 | 0.20-0.27 | 0.22-0.25 | 2.74-3.58 | 0.60-0.64 | 0.81-0.91 | Rust faster 13.4x | Rust faster 2.6x | Rust faster 3.7x |
| CM02 | 85 of 85 | 0.17-0.24 | 0.19-0.23 | 0.20-0.21 | 0.46-0.50 | 0.45-0.52 | 0.75-0.93 | Rust faster 2.3x | Rust faster 2.4x | Rust faster 4.1x |
| FS01 | 88 of 88 | 0.23-0.28 | 0.11-0.15 | 0.27-0.30 | 5.26-5.66 | 2.94-3.08 | 0.93-1.39 | answers differ (rust-off 5 of 88) | answers differ (rust-off 5 of 88) | answers differ (rust-off 5 of 88; termbox 27 of 88) |
| EX01 | 100 of 100 | 3.15-3.62 | 3.14-3.61 | 3.37-3.88 | 29.7-30.8 | 4.34-4.41 | 27.0-37.7 | Rust faster 8.3x [with rust-ord; rust-off: answers differ (rust-off 82 of 100)] | Rust faster 1.2x [with rust-ord; rust-off: answers differ (rust-off 82 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 82 of 100; termbox 100 of 100)] |
| EX02 | 100 of 100 | 0.77-0.81 | 0.56-0.62 | 0.82-0.85 | 4.85-4.90 | 0.76-0.81 | 6.05-8.07 | answers differ (rust-off 46 of 100) | answers differ (rust-off 46 of 100; js-sqlite-v2 19 of 100) | answers differ (rust-off 46 of 100; termbox 98 of 100) |
| EX03 | 100 of 100 | 3.76-4.03 | 0.43-0.64 | 3.37-4.18 | 8.18-8.60 | 10.8-10.9 | 11.9-13.4 | Rust faster 2.2x | Rust faster 2.8x | answers differ (termbox 100 of 100) |
| EX04 | 34 of 58 | 19.6-24.4 | 0.68-0.76 | 20.6-22.6 | 116-119 | 47.9-48.3 | 9.16-10.8 | Rust faster 5.4x | Rust faster 2.2x | answers differ (termbox 34 of 34) |
| EX05 | 99 of 99 | 0.94-1.09 | 0.50-0.61 | 1.05-1.12 | 3.68-3.75 | 0.77-0.83 | 5.11-8.23 | Rust faster 3.4x [with rust-ord; rust-off: answers differ (rust-off 8 of 99)] | answers differ (js-sqlite-v2 2 of 99) [with rust-ord; rust-off: answers differ (rust-off 8 of 99; js-sqlite-v2 2 of 99)] | answers differ (termbox 99 of 99) [with rust-ord; rust-off: answers differ (rust-off 8 of 99; termbox 99 of 99)] |
| EX06 | 19 of 19 | 0.79-1.19 | 0.47-0.67 | 1.07-1.17 | 0.84-13.2 | 0.79-0.80 | 6.11-6.39 | answers differ (rust-off 18 of 19) | answers differ (rust-off 18 of 19; js-sqlite-v2 18 of 19) | answers differ (rust-off 18 of 19; termbox 19 of 19) |
| EX07 | 100 of 100 | 5.87-6.39 | 1.49-1.63 | 6.04-6.43 | 19.1-23.6 | 15.1-15.5 | 13.3-17.5 | Rust faster 3.5x | Rust faster 2.5x | answers differ (termbox 100 of 100) |
| EX08 | 100 of 100 | 2.60-2.74 | 2.11-2.20 | 2.39-2.56 | 14.5-14.8 | 1.89-2.91 | 7.70-10.5 | Rust faster 5.5x | tie | answers differ (termbox 100 of 100) |

### published pools, first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox | Rust vs js-builtin | Rust vs js-sqlite-v2 | Rust vs termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| LK01 | 100 of 100 | 1.16-1.28 | 1.19-1.35 | 1.21-1.31 | 3.01-3.12 | 3.90-3.93 | 5.97-8.35 | Rust faster 2.5x | Rust faster 3.2x | Rust faster 5.9x |
| LK02 | 100 of 100 | 1.76-2.05 | 1.82-2.47 | 1.51-1.96 | 6.05-6.35 | 3.67-3.84 | 4.71-7.00 | Rust faster 3.3x | Rust faster 2.0x | Rust faster 3.1x |
| LK03 | 100 of 100 | 0.61-0.82 | 0.76-0.86 | 0.71-0.92 | 1.83-1.86 | 2.34-2.38 | 4.15-6.21 | Rust faster 2.6x | Rust faster 3.3x | answers differ (termbox 3 of 100) |
| LK04 | 100 of 100 | 0.90-0.96 | 0.98-1.04 | 0.88-1.11 | 55.6-56.5 | 2.16-2.17 | 3.02-4.68 | Rust faster 60.4x | Rust faster 2.3x | answers differ (termbox 33 of 100) |
| LK05 | 0 | no request with a full answer |
| VC01 | 100 of 100 | 1.01-1.19 | 0.95-1.19 | 1.14-1.25 | 2.48-2.51 | 2.54-2.57 | 4.21-5.58 | Rust faster 2.3x | Rust faster 2.3x | Rust faster 4.4x |
| VC02 | 100 of 100 | 1.09-1.36 | 1.10-1.42 | 0.98-1.29 | 2.87-3.40 | 2.53-3.49 | 3.40-6.42 | Rust faster 2.6x | Rust faster 2.5x | Rust faster 4.0x |
| VC03 | 99 of 99 | 1.12-1.74 | 1.30-1.39 | 1.31-1.55 | 16.4-17.7 | 2.93-2.96 | 5.47-6.81 | Rust faster 11.9x | Rust faster 2.1x | Rust faster 4.3x |
| SS01 | 100 of 100 | 0.74-0.77 | 0.55-0.79 | 0.67-0.77 | 1.49-1.50 | 1.70-1.77 | 2.54-4.14 | Rust faster 2.0x | Rust faster 2.3x | Rust faster 4.4x |
| CM01 | 96 of 96 | 0.73-0.77 | 0.64-0.80 | 0.56-0.74 | 22.2-31.3 | 3.52-3.62 | 1.87-2.24 | Rust faster 35.6x | Rust faster 4.8x | Rust faster 2.7x |
| CM02 | 85 of 85 | 0.58-0.60 | 0.73-0.84 | 0.76-0.81 | 2.65-2.74 | 2.73-2.84 | 1.71-1.77 | Rust faster 4.6x | Rust faster 4.7x | Rust faster 2.9x |
| FS01 | 92 of 92 | 0.85-1.11 | 0.99-1.08 | 1.01-1.08 | 19.5-24.4 | 18.5-19.0 | 2.26-4.01 | answers differ (rust-off 7 of 92) | answers differ (rust-off 7 of 92) | answers differ (rust-off 7 of 92; termbox 32 of 92) |
| EX01 | 100 of 100 | 7.84-9.20 | 7.63-8.23 | 9.31-10.0 | 256-268 | 39.2 | 67.1-75.3 | Rust faster 27.1x [with rust-ord; rust-off: answers differ (rust-off 87 of 100)] | Rust faster 4.1x [with rust-ord; rust-off: answers differ (rust-off 87 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 87 of 100; termbox 100 of 100)] |
| EX02 | 99 of 99 | 1.76-1.99 | 1.49-1.61 | 1.92-2.01 | 47.4-50.4 | 5.09-5.46 | 11.8-14.0 | answers differ (rust-off 49 of 99) | answers differ (rust-off 49 of 99; js-sqlite-v2 13 of 99) | answers differ (rust-off 49 of 99; termbox 98 of 99) |
| EX03 | 100 of 100 | 7.54-8.06 | 6.94-7.44 | 7.11-8.07 | 81.6-88.2 | 111-116 | 51.4-63.5 | Rust faster 10.9x | Rust faster 14.6x | answers differ (termbox 100 of 100) |
| EX04 | 37 of 57 | 53.6-59.4 | 37.9-40.4 | 52.6-59.9 | 1914-2014 | 3037-3208 | 86.7-121 | answers differ (js-builtin 2 of 37) | Rust faster 55.2x | answers differ (termbox 37 of 37) |
| EX05 | 93 of 100 | 2.62-2.87 | 1.91-2.33 | 2.65-2.77 | 1368-1682 | 5.57-5.97 | 14.4-15.3 | Rust faster 562.7x [with rust-ord; rust-off: answers differ (rust-off 4 of 93)] | Rust faster 2.1x [with rust-ord; rust-off: answers differ (rust-off 4 of 93)] | answers differ (termbox 93 of 93) [with rust-ord; rust-off: answers differ (rust-off 4 of 93; termbox 93 of 93)] |
| EX06 | 19 of 19 | 5.67-7.80 | 2.79-3.72 | 4.64-4.86 | 511-542 | 5.05-5.57 | 10.5-13.2 | answers differ (rust-off 18 of 19) | answers differ (rust-off 18 of 19; js-sqlite-v2 18 of 19) | answers differ (rust-off 18 of 19; termbox 19 of 19) |
| EX07 | 100 of 100 | 15.7-16.4 | 15.1-16.3 | 14.4-16.4 | 363-382 | 181-189 | 31.1-67.6 | Rust faster 23.2x | Rust faster 11.5x | answers differ (termbox 100 of 100) |
| EX08 | 100 of 100 | 4.70-5.12 | 3.83-4.02 | 3.96-5.10 | 299-333 | 158-188 | 15.1-16.1 | Rust faster 64.4x | Rust faster 35.2x | answers differ (termbox 100 of 100) |

### generated pools, first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox | Rust vs js-builtin | Rust vs js-sqlite-v2 | Rust vs termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| LK01 | 100 of 100 | 0.53-0.58 | 0.49-0.59 | 0.46-0.58 | 0.47-0.51 | 0.54-0.62 | 1.06-1.30 | Rust slower 1.1x | tie | Rust faster 2.1x |
| LK02 | 100 of 100 | 0.77-0.84 | 0.65-0.80 | 0.69-0.83 | 0.89-0.99 | 0.46-0.51 | 1.10-1.74 | Rust faster 1.2x | Rust slower 1.7x | answers differ (termbox 30 of 100) |
| LK03 | 100 of 100 | 0.17-0.28 | 0.20-0.25 | 0.18-0.28 | 0.39-0.44 | 0.35-0.37 | 2.27-2.73 | Rust faster 1.8x | Rust faster 1.6x | answers differ (termbox 8 of 100) |
| LK04 | 100 of 100 | 0.42-0.45 | 0.44-0.47 | 0.39-0.43 | 30.8-45.3 | 0.36-0.42 | 1.06-1.54 | Rust faster 87.7x | tie | answers differ (termbox 34 of 100) |
| LK05 | 0 | no request with a full answer |
| VC01 | 100 of 100 | 0.44-0.61 | 0.54-0.62 | 0.53-0.56 | 0.41-0.44 | 0.38-0.39 | 1.47-1.66 | Rust slower 1.2x | Rust slower 1.4x | Rust faster 3.0x |
| VC02 | 100 of 100 | 0.53-0.59 | 0.40-0.58 | 0.45-0.61 | 0.46-0.50 | 0.40-0.46 | 1.41-1.65 | Rust slower 1.2x | Rust slower 1.3x | Rust faster 2.7x |
| VC03 | 87 of 87 | 0.70-0.71 | 0.50-0.70 | 0.69-0.73 | 0.49-0.53 | 0.48-0.53 | 1.90-2.16 | Rust slower 1.4x | Rust slower 1.4x | Rust faster 2.9x |
| SS01 | 100 of 100 | 0.26-0.30 | 0.19-0.24 | 0.24-0.27 | 0.27-0.39 | 0.33-0.38 | 1.05-1.48 | tie | Rust faster 1.3x | Rust faster 4.5x |
| CM01 | 100 of 100 | 0.22-0.25 | 0.20-0.27 | 0.22-0.25 | 2.64-2.77 | 0.54-0.55 | 0.86-1.06 | Rust faster 11.5x | Rust faster 2.3x | Rust faster 4.1x |
| CM02 | 56 of 56 | 0.21-0.23 | 0.21-0.23 | 0.20-0.23 | 0.48-0.54 | 0.49-0.51 | 0.94-0.95 | Rust faster 2.3x | Rust faster 2.3x | Rust faster 4.3x |
| FS01 | 100 of 100 | 0.24-0.31 | 0.25-0.31 | 0.25-0.30 | 5.62-6.01 | 3.06-3.22 | 0.88-1.21 | answers differ (rust-off 13 of 100) | answers differ (rust-off 13 of 100) | answers differ (rust-off 13 of 100; termbox 15 of 100) |
| EX01 | 100 of 100 | 1.05-1.25 | 1.15-1.26 | 1.24-1.31 | 6.32-6.54 | 1.48-1.72 | 12.6-15.7 | Rust faster 5.1x [with rust-ord; rust-off: answers differ (rust-off 28 of 100)] | Rust faster 1.3x [with rust-ord; rust-off: answers differ (rust-off 28 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 28 of 100; termbox 100 of 100)] |
| EX02 | 100 of 100 | 0.63-0.66 | 0.66-0.75 | 0.64-0.69 | 1.17-1.71 | 0.69-0.74 | 3.27-4.04 | answers differ (rust-off 53 of 100) | answers differ (rust-off 53 of 100; js-sqlite-v2 22 of 100) | answers differ (rust-off 53 of 100; termbox 97 of 100) |
| EX03 | 100 of 100 | 1.43-1.53 | 1.42-1.49 | 1.37-1.45 | 1.87-2.15 | 1.71-1.96 | 5.28-5.95 | Rust faster 1.4x | Rust faster 1.2x | answers differ (termbox 63 of 100) |
| EX04 | 100 of 100 | 1.17-1.37 | 1.25-1.26 | 1.13-1.28 | 5.85-6.16 | 2.92-3.03 | 5.15-8.36 | Rust faster 4.7x | Rust faster 2.3x | answers differ (termbox 100 of 100) |
| EX05 | 81 of 100 | 0.62-0.69 | 0.59-0.67 | 0.60-0.76 | 285-290 | 0.66-0.67 | 3.11-3.89 | Rust faster 421.4x [with rust-ord; rust-off: answers differ (rust-off 2 of 81)] | answers differ (js-sqlite-v2 1 of 81) [with rust-ord; rust-off: answers differ (rust-off 2 of 81; js-sqlite-v2 1 of 81)] | answers differ (termbox 81 of 81) [with rust-ord; rust-off: answers differ (rust-off 2 of 81; termbox 81 of 81)] |
| EX06 | 80 of 100 | 1.06-1.22 | 0.66-0.89 | 0.98-1.24 | 197-199 | 0.61-0.67 | 2.53-3.19 | answers differ (rust-off 17 of 80) | answers differ (rust-off 17 of 80; js-sqlite-v2 17 of 80) | answers differ (rust-off 17 of 80; termbox 80 of 80) |
| EX07 | 100 of 100 | 2.06-2.43 | 2.16-2.26 | 2.04-2.51 | 66.6-80.8 | 3.24-3.32 | 6.46-7.61 | Rust faster 32.9x | Rust faster 1.5x | answers differ (termbox 89 of 100) |
| EX08 | 100 of 100 | 1.89-1.97 | 1.77-1.85 | 1.53-1.77 | 12.5-15.3 | 9.78-9.97 | 6.37-6.97 | Rust faster 7.2x | Rust faster 5.1x | answers differ (termbox 100 of 100) |

### generated pools, repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox | Rust vs js-builtin | Rust vs js-sqlite-v2 | Rust vs termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| LK01 | 100 of 100 | 0.70-0.72 | 0.11-0.19 | 0.68-0.74 | 0.44-0.50 | 0.52-0.56 | 1.42-1.48 | Rust slower 1.5x | Rust slower 1.3x | Rust faster 2.1x |
| LK02 | 100 of 100 | 0.75-0.80 | 0.09-0.18 | 0.79 | 0.81-0.88 | 0.46-0.48 | 1.41-1.52 | Rust faster 1.1x | Rust slower 1.6x | answers differ (termbox 30 of 100) |
| LK03 | 100 of 100 | 0.24-0.27 | 0.10-0.14 | 0.22-0.29 | 0.38-0.43 | 0.35-0.40 | 1.45-1.49 | Rust faster 1.6x | Rust faster 1.5x | answers differ (termbox 8 of 100) |
| LK04 | 100 of 100 | 0.41-0.46 | 0.11-0.15 | 0.38-0.46 | 28.0-44.1 | 0.37-0.42 | 1.29-1.52 | Rust faster 83.0x | tie | answers differ (termbox 34 of 100) |
| LK05 | 0 | no request with a full answer |
| VC01 | 100 of 100 | 0.57-0.59 | 0.58 | 0.41-0.60 | 0.41-0.51 | 0.46-0.47 | 1.63-1.72 | Rust slower 1.3x | Rust slower 1.3x | Rust faster 2.9x |
| VC02 | 100 of 100 | 0.58-0.59 | 0.56-0.58 | 0.55-0.59 | 0.46-0.50 | 0.40-0.50 | 1.38-1.65 | Rust slower 1.2x | Rust slower 1.3x | Rust faster 2.6x |
| VC03 | 87 of 87 | 0.68-0.70 | 0.48-0.69 | 0.70-0.71 | 0.47-0.53 | 0.51-0.54 | 1.83-1.94 | Rust slower 1.4x | Rust slower 1.3x | Rust faster 2.7x |
| SS01 | 100 of 100 | 0.23-0.33 | 0.21-0.32 | 0.27-0.30 | 0.34-0.39 | 0.29-0.36 | 1.38-1.51 | Rust faster 1.3x | tie | Rust faster 5.1x |
| CM01 | 100 of 100 | 0.23-0.26 | 0.21-0.24 | 0.23-0.27 | 2.62-2.75 | 0.57-0.60 | 0.92-0.99 | Rust faster 11.0x | Rust faster 2.4x | Rust faster 3.9x |
| CM02 | 56 of 56 | 0.18-0.23 | 0.19-0.23 | 0.22-0.25 | 0.51-0.55 | 0.45-0.51 | 0.88-0.98 | Rust faster 2.6x | Rust faster 2.3x | Rust faster 4.5x |
| FS01 | 100 of 100 | 0.24-0.32 | 0.11-0.18 | 0.24-0.30 | 5.52-6.17 | 3.12-3.19 | 0.96-1.10 | answers differ (rust-off 13 of 100) | answers differ (rust-off 13 of 100) | answers differ (rust-off 13 of 100; termbox 15 of 100) |
| EX01 | 100 of 100 | 0.96-1.18 | 0.95-0.99 | 1.10-1.40 | 6.27-6.46 | 1.42-1.59 | 11.8-13.7 | Rust faster 5.1x [with rust-ord; rust-off: answers differ (rust-off 28 of 100)] | Rust faster 1.2x [with rust-ord; rust-off: answers differ (rust-off 28 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 28 of 100; termbox 100 of 100)] |
| EX02 | 100 of 100 | 0.64-0.67 | 0.54-0.56 | 0.63-0.67 | 1.04-1.12 | 0.71-0.75 | 3.53-3.93 | answers differ (rust-off 53 of 100) | answers differ (rust-off 53 of 100; js-sqlite-v2 22 of 100) | answers differ (rust-off 53 of 100; termbox 97 of 100) |
| EX03 | 100 of 100 | 1.41-1.49 | 0.40-0.49 | 1.43-1.47 | 1.63-1.82 | 1.70-1.93 | 4.78-5.13 | Rust faster 1.2x | Rust faster 1.3x | answers differ (termbox 63 of 100) |
| EX04 | 100 of 100 | 1.20-1.34 | 0.56-0.62 | 1.33-1.36 | 4.11-4.49 | 2.83-2.98 | 4.06-4.52 | Rust faster 3.4x | Rust faster 2.3x | answers differ (termbox 100 of 100) |
| EX05 | 100 of 100 | 0.68-0.73 | 0.62-0.71 | 0.68-0.70 | 1.00-1.08 | 0.65-0.68 | 3.68-4.40 | Rust faster 1.5x [with rust-ord; rust-off: answers differ (rust-off 3 of 100)] | answers differ (js-sqlite-v2 4 of 100) [with rust-ord; rust-off: answers differ (rust-off 3 of 100; js-sqlite-v2 4 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 3 of 100; termbox 100 of 100)] |
| EX06 | 100 of 100 | 1.01-1.12 | 0.59-0.62 | 1.08-1.21 | 187-189 | 0.61-0.66 | 2.57-2.72 | answers differ (rust-off 20 of 100) | answers differ (rust-off 20 of 100; js-sqlite-v2 20 of 100) | answers differ (rust-off 20 of 100; termbox 100 of 100) |
| EX07 | 100 of 100 | 2.11-2.20 | 0.45-0.53 | 2.10-2.48 | 9.00-11.5 | 2.76-2.94 | 6.73-7.45 | Rust faster 4.8x | Rust faster 1.3x | answers differ (termbox 89 of 100) |
| EX08 | 100 of 100 | 1.98-2.16 | 1.64-1.79 | 1.40-1.82 | 10.3-10.8 | 9.62-9.90 | 5.86-6.87 | Rust faster 5.1x | Rust faster 4.7x | answers differ (termbox 100 of 100) |

### generated pools, first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox | Rust vs js-builtin | Rust vs js-sqlite-v2 | Rust vs termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| LK01 | 100 of 100 | 1.78-1.86 | 1.68-1.98 | 1.62-1.84 | 2.04-2.54 | 3.01-3.05 | 2.30-2.74 | Rust faster 1.3x | Rust faster 1.7x | Rust faster 1.4x |
| LK02 | 100 of 100 | 1.65-2.10 | 1.83-2.08 | 1.74-2.04 | 4.90-5.30 | 2.62-3.13 | 2.68-3.28 | Rust faster 2.7x | Rust faster 1.5x | answers differ (termbox 25 of 100) |
| LK03 | 100 of 100 | 0.79-0.82 | 0.64-0.87 | 0.77-0.91 | 1.69-2.10 | 2.14-2.33 | 3.26-4.27 | Rust faster 2.3x | Rust faster 2.8x | answers differ (termbox 5 of 100) |
| LK04 | 100 of 100 | 1.04-1.06 | 1.01-1.11 | 0.99-1.09 | 54.7-56.8 | 1.84-2.01 | 2.04-2.57 | Rust faster 53.2x | Rust faster 1.8x | answers differ (termbox 27 of 100) |
| LK05 | 0 | no request with a full answer |
| VC01 | 100 of 100 | 1.22-1.44 | 1.21-1.41 | 1.29-1.37 | 2.20-2.54 | 2.24-2.25 | 2.86-3.50 | Rust faster 1.8x | Rust faster 1.7x | Rust faster 2.4x |
| VC02 | 100 of 100 | 1.26-1.37 | 0.92-1.36 | 1.23-1.35 | 2.18-2.62 | 2.11-3.83 | 2.57-3.24 | Rust faster 1.8x | Rust faster 2.3x | Rust faster 2.2x |
| VC03 | 73 of 73 | 1.56-1.78 | 1.09-1.70 | 1.51-1.73 | 4.92-5.93 | 2.69-2.78 | 3.39-3.79 | Rust faster 3.2x | Rust faster 1.6x | Rust faster 2.1x |
| SS01 | 100 of 100 | 0.77-0.85 | 0.68-0.83 | 0.73-0.74 | 1.32-1.67 | 1.55-1.60 | 2.47-2.52 | Rust faster 1.8x | Rust faster 1.9x | Rust faster 3.1x |
| CM01 | 100 of 100 | 0.75-0.83 | 0.75-0.81 | 0.69-0.83 | 22.4-25.2 | 3.25-3.50 | 1.52-1.60 | Rust faster 30.1x | Rust faster 4.3x | Rust faster 2.0x |
| CM02 | 56 of 56 | 0.74-0.77 | 0.79-0.84 | 0.70-0.87 | 2.98-3.36 | 3.22-3.29 | 1.26-1.48 | Rust faster 4.2x | Rust faster 4.3x | Rust faster 1.8x |
| FS01 | 100 of 100 | 1.02-1.13 | 1.00-1.07 | 0.91-1.21 | 18.5-24.6 | 19.6-20.0 | 1.54-2.06 | answers differ (rust-off 5 of 100) | answers differ (rust-off 5 of 100) | answers differ (rust-off 5 of 100; termbox 13 of 100) |
| EX01 | 100 of 100 | 4.25-5.17 | 4.66-5.95 | 4.93-5.88 | 89.9-97.1 | 22.7-23.7 | 35.8-42.6 | Rust faster 17.3x [with rust-ord; rust-off: answers differ (rust-off 33 of 100)] | Rust faster 4.3x [with rust-ord; rust-off: answers differ (rust-off 33 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 33 of 100; termbox 100 of 100)] |
| EX02 | 100 of 100 | 1.73-1.94 | 1.97-2.13 | 1.73-2.17 | 72.7-72.8 | 4.75-5.45 | 10.3-11.4 | answers differ (rust-off 39 of 100) | answers differ (rust-off 39 of 100; js-sqlite-v2 20 of 100) | answers differ (rust-off 39 of 100; termbox 100 of 100) |
| EX03 | 100 of 100 | 3.31-3.51 | 3.42-3.84 | 3.31-3.33 | 27.7-29.5 | 34.4-35.3 | 14.9-20.0 | Rust faster 8.4x | Rust faster 10.2x | answers differ (termbox 65 of 100) |
| EX04 | 97 of 97 | 4.42-4.76 | 3.63-4.76 | 3.94-4.27 | 21.7-22.4 | 96.8-98.6 | 14.6-19.3 | answers differ (rust-off 1 of 97) | answers differ (rust-off 1 of 97; js-sqlite-v2 1 of 97) | answers differ (rust-off 1 of 97; termbox 97 of 97) |
| EX05 | 100 of 100 | 1.54-1.70 | 1.75-1.81 | 1.56-1.74 | 900-949 | 3.91-4.28 | 8.30-8.45 | Rust faster 559.0x [with rust-ord; rust-off: answers differ (rust-off 5 of 100)] | answers differ (js-sqlite-v2 3 of 100) [with rust-ord; rust-off: answers differ (rust-off 5 of 100; js-sqlite-v2 3 of 100)] | answers differ (termbox 100 of 100) [with rust-ord; rust-off: answers differ (rust-off 5 of 100; termbox 100 of 100)] |
| EX06 | 100 of 100 | 4.18-5.05 | 1.80-2.05 | 4.78-5.32 | 464-484 | 3.42-3.76 | 5.93-8.84 | answers differ (rust-off 23 of 100) | answers differ (rust-off 23 of 100; js-sqlite-v2 23 of 100) | answers differ (rust-off 23 of 100; termbox 100 of 100) |
| EX07 | 100 of 100 | 13.5-14.9 | 14.2-18.2 | 14.1-14.2 | 431-458 | 161-179 | 19.0-28.0 | Rust faster 31.3x | Rust faster 11.9x | answers differ (termbox 84 of 100) |
| EX08 | 100 of 100 | 4.84-5.42 | 3.94-4.05 | 4.52-5.17 | 180-190 | 108-124 | 12.3-14.7 | Rust faster 36.1x | Rust faster 22.5x | answers differ (termbox 100 of 100) |

### Verdict counts (cases out of 20)

| pools | pass | against | Rust faster | tie | Rust slower | answers differ | too slow | other |
|---|---|---|---|---|---|---|---|---|
| published | first use, 1 client | js-builtin | 13 | 2 | 1 | 3 | 0 | 0 |
| published | first use, 1 client | js-sqlite-v2 | 11 | 3 | 1 | 4 | 0 | 0 |
| published | first use, 1 client | termbox | 8 | 0 | 0 | 11 | 0 | 0 |
| published | repeat, 1 client | js-builtin | 12 | 3 | 1 | 3 | 0 | 0 |
| published | repeat, 1 client | js-sqlite-v2 | 8 | 4 | 3 | 4 | 0 | 0 |
| published | repeat, 1 client | termbox | 8 | 0 | 0 | 11 | 0 | 0 |
| published | first use, 8 clients | js-builtin | 15 | 0 | 0 | 4 | 0 | 0 |
| published | first use, 8 clients | js-sqlite-v2 | 16 | 0 | 0 | 3 | 0 | 0 |
| published | first use, 8 clients | termbox | 8 | 0 | 0 | 11 | 0 | 0 |
| generated | first use, 1 client | js-builtin | 11 | 1 | 4 | 3 | 0 | 0 |
| generated | first use, 1 client | js-sqlite-v2 | 9 | 2 | 4 | 4 | 0 | 0 |
| generated | first use, 1 client | termbox | 7 | 0 | 0 | 12 | 0 | 0 |
| generated | repeat, 1 client | js-builtin | 12 | 0 | 4 | 3 | 0 | 0 |
| generated | repeat, 1 client | js-sqlite-v2 | 8 | 2 | 5 | 4 | 0 | 0 |
| generated | repeat, 1 client | termbox | 7 | 0 | 0 | 12 | 0 | 0 |
| generated | first use, 8 clients | js-builtin | 15 | 0 | 0 | 4 | 0 | 0 |
| generated | first use, 8 clients | js-sqlite-v2 | 14 | 0 | 0 | 5 | 0 | 0 |
| generated | first use, 8 clients | termbox | 7 | 0 | 0 | 12 | 0 | 0 |

### Answer check: requests whose answer differs from the oracle, class full, by pass (requests differing in any repeat / requests compared)

| pools | case | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox |
|---|---|---|---|---|---|---|---|
| published | LK01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| published | LK02 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| published | LK03 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 1/100 1/100 3/100 (display) |
| published | LK04 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 33/100 33/100 33/100 (display) |
| published | LK05 | - - - | - - - | - - - | - - - | - - - | - - - |
| published | VC01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| published | VC02 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| published | VC03 | 0/100 0/100 0/99 | 0/100 0/100 0/99 | 0/100 0/100 0/99 | 0/100 0/100 0/99 | 0/100 0/100 0/99 | 0/100 0/100 0/99 |
| published | SS01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| published | CM01 | 0/98 0/98 0/96 | 0/98 0/98 0/96 | 0/98 0/98 0/96 | 0/98 0/98 0/96 | 0/98 0/98 0/96 | 0/98 0/98 0/96 |
| published | CM02 | 0/85 0/85 0/85 | 0/85 0/85 0/85 | 0/85 0/85 0/85 | 0/85 0/85 0/85 | 0/85 0/85 0/85 | 0/85 0/85 0/85 |
| published | FS01 | 5/88 5/88 7/92 (codes (complete page), total) | 5/88 5/88 7/92 (codes (complete page), total) | 5/88 5/88 7/92 (codes (complete page), total) | 0/88 0/88 0/92 | 0/88 0/88 0/92 | 27/88 27/88 32/92 (codes (complete page), total) |
| published | EX01 | 82/100 82/100 87/100 (codes (truncated page)) | 82/100 82/100 87/100 (codes (truncated page)) | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 100/100 100/100 100/100 (codes (truncated page), total omitted) |
| published | EX02 | 46/100 46/100 49/99 (codes (complete page), codes (truncated page), row count, total) | 46/100 46/100 49/99 (codes (complete page), codes (truncated page), row count, total) | 35/100 35/100 35/99 (codes (complete page), row count, total) | 0/100 0/100 0/99 | 19/100 19/100 13/99 (codes (truncated page)) | 98/100 98/100 98/99 (codes (truncated page), row count, total omitted) |
| published | EX03 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 100/100 100/100 100/100 (codes (truncated page), order, row count) |
| published | EX04 | 0/19 0/34 0/37 | 0/19 0/34 0/37 | 0/19 0/34 0/37 | 0/19 0/34 2/37 (transport) | 0/19 0/34 0/37 | 19/19 34/34 37/37 (codes (truncated page), display, order, row count, total omitted) |
| published | EX05 | 5/80 8/99 4/93 (codes (truncated page)) | 5/80 8/99 4/93 (codes (truncated page)) | 0/80 0/99 0/93 | 0/80 0/99 0/93 | 2/80 2/99 0/93 (codes (truncated page)) | 80/80 99/99 93/93 (codes (truncated page), total omitted) |
| published | EX06 | 18/19 18/19 18/19 (codes (truncated page)) | 18/19 18/19 18/19 (codes (truncated page)) | 18/19 18/19 18/19 (codes (truncated page)) | 0/19 0/19 0/19 | 18/19 18/19 18/19 (codes (truncated page)) | 19/19 19/19 19/19 (codes (truncated page), display, total omitted) |
| published | EX07 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 100/100 100/100 100/100 (codes (complete page), codes (truncated page), display, order, row count) |
| published | EX08 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 100/100 100/100 100/100 (codes (truncated page), order, row count, total omitted) |
| generated | LK01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| generated | LK02 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 30/100 30/100 25/100 (display, status) |
| generated | LK03 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 8/100 8/100 5/100 (display) |
| generated | LK04 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 34/100 34/100 27/100 (display, status) |
| generated | LK05 | - - - | - - - | - - - | - - - | - - - | - - - |
| generated | VC01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| generated | VC02 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| generated | VC03 | 0/87 0/87 0/73 | 0/87 0/87 0/73 | 0/87 0/87 0/73 | 0/87 0/87 0/73 | 0/87 0/87 0/73 | 0/87 0/87 0/73 |
| generated | SS01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| generated | CM01 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 |
| generated | CM02 | 0/56 0/56 0/56 | 0/56 0/56 0/56 | 0/56 0/56 0/56 | 0/56 0/56 0/56 | 0/56 0/56 0/56 | 0/56 0/56 0/56 |
| generated | FS01 | 13/100 13/100 5/100 (codes (complete page), total) | 13/100 13/100 5/100 (codes (complete page), total) | 13/100 13/100 5/100 (codes (complete page), total) | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 15/100 15/100 13/100 (codes (complete page), total) |
| generated | EX01 | 28/100 28/100 33/100 (codes (truncated page)) | 28/100 28/100 33/100 (codes (truncated page)) | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 100/100 100/100 100/100 (codes (truncated page), row count, total omitted) |
| generated | EX02 | 53/100 53/100 39/100 (codes (complete page), codes (truncated page), row count, total) | 53/100 53/100 39/100 (codes (complete page), codes (truncated page), row count, total) | 43/100 43/100 32/100 (codes (complete page), row count, total) | 0/100 0/100 0/100 | 22/100 22/100 20/100 (codes (truncated page)) | 97/100 97/100 100/100 (codes (truncated page), row count, total omitted) |
| generated | EX03 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 63/100 63/100 65/100 (codes (complete page), codes (truncated page), order, row count) |
| generated | EX04 | 0/100 0/100 1/97 (row count, total) | 0/100 0/100 1/97 (row count, total) | 0/100 0/100 1/97 (row count, total) | 0/100 0/100 0/97 | 0/100 0/100 1/97 (row count, total) | 100/100 100/100 97/97 (codes (truncated page), display, order, row count, total omitted) |
| generated | EX05 | 2/81 3/100 5/100 (codes (truncated page)) | 2/81 3/100 5/100 (codes (truncated page)) | 0/81 0/100 0/100 | 0/81 0/100 0/100 | 1/81 4/100 3/100 (codes (truncated page)) | 81/81 100/100 100/100 (codes (truncated page), total omitted) |
| generated | EX06 | 17/80 20/100 23/100 (codes (truncated page)) | 17/80 20/100 23/100 (codes (truncated page)) | 17/80 20/100 23/100 (codes (truncated page)) | 0/80 0/100 0/100 | 17/80 20/100 23/100 (codes (truncated page)) | 80/80 100/100 100/100 (codes (truncated page), display, row count, total omitted) |
| generated | EX07 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 89/100 89/100 84/100 (codes (complete page), codes (truncated page), display, order, row count) |
| generated | EX08 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 0/100 0/100 0/100 | 100/100 100/100 100/100 (codes (truncated page), order, row count, total omitted) |

### Other answer classes, timed separately (median ms lowest-highest; differing/compared)

| pools | case | pass | class | n | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox |
|---|---|---|---|---|---|---|---|---|---|---|
| published | LK05 | A | error | 100 of 100 | 0.19-0.23 | 0.20-0.23 | 0.18-0.22 | 0.32-0.34 | 0.33-0.38 | 1.56-1.59 |
| published | LK05 | B | error | 100 of 100 | 0.23-0.25 | 0.25-0.27 | 0.17-0.22 | 0.35-0.39 | 0.32-0.40 | 1.63-1.66 |
| published | LK05 | C | error | 100 of 100 | 0.41-0.60 | 0.54-0.60 | 0.56-0.60 | 1.79-1.82 | 1.82-1.85 | 3.31-4.66 |
| published | VC03 | C | negative | 1 of 1 | 1.07-1.70 | 0.90-1.94 | 1.15-2.00 | 22.0-22.5 | 3.50-4.03 | 16.9-19.9 (1/1 differ: display) |
| published | CM01 | A | negative | 2 of 2 | 0.16-0.21 | 0.18-0.25 | 0.19-0.22 | 2.80-3.60 | 0.60-0.62 | 0.83-1.00 |
| published | CM01 | B | negative | 2 of 2 | 0.19-0.24 | 0.18-0.26 | 0.20-0.23 | 2.63-3.49 | 0.57-2.65 | 0.78-0.88 |
| published | CM01 | C | negative | 4 of 4 | 0.61-0.86 | 0.87-1.17 | 0.78-0.93 | 19.4-24.0 | 2.90-3.25 | 1.61-2.48 |
| published | CM02 | A | negative | 12 of 12 | 0.19-0.21 | 0.18-0.21 | 0.20-0.21 | 0.58-0.63 | 0.55-0.57 | 1.09-1.20 (12/12 differ: result) |
| published | CM02 | A | error | 3 of 3 | 0.15-0.20 | 0.18 | 0.15-0.20 | 0.41-0.49 | 0.37-0.45 | 0.93-1.08 (3/3 differ: status) |
| published | CM02 | B | negative | 12 of 12 | 0.17-0.22 | 0.21-0.23 | 0.19-0.21 | 0.50-0.54 | 0.49-0.54 | 0.79-0.93 (12/12 differ: result) |
| published | CM02 | B | error | 3 of 3 | 0.17-0.21 | 0.16-0.20 | 0.17-0.20 | 0.39-0.44 | 0.37-0.45 | 0.81-1.09 (3/3 differ: status) |
| published | CM02 | C | negative | 9 of 9 | 0.44-0.95 | 0.55-0.73 | 0.34-0.81 | 2.83-3.13 | 2.82-2.87 | 1.56-1.67 (9/9 differ: result) |
| published | CM02 | C | error | 6 of 6 | 0.67-1.70 | 0.39-0.76 | 0.48-1.03 | 2.46-2.67 | 2.65-2.77 | 1.49-1.72 (6/6 differ: status) |
| published | FS01 | A | empty | 12 of 12 | 0.15-0.17 | 0.16-0.20 | 0.16-0.17 | 1.87-1.94 | 1.31 | 1.30-1.45 (12/12 differ: codes (complete page), total) |
| published | FS01 | B | empty | 12 of 12 | 0.17-0.23 | 0.11-0.15 | 0.22-0.24 | 1.72-1.87 | 1.08-1.23 | 0.95-1.44 (12/12 differ: codes (complete page), total) |
| published | FS01 | C | empty | 8 of 8 | 0.72-1.09 | 0.68-0.78 | 0.65-1.45 | 4.54-4.61 | 5.40-8.21 | 2.04-3.79 (8/8 differ: codes (complete page), total) |
| published | EX02 | C | empty | 1 of 1 | 1.30-1.89 | 1.22-2.00 | 1.47-3.95 | 91.8-93.7 | 4.04-4.66 | 16.3-19.2 (1/1 differ: total omitted) |
| published | EX04 | C | empty | 1 of 1 | 19.1-28.2 | 7.08-20.3 | 18.5-24.4 | 7132-7598 | 1651-1714 | 47.6-67.6 (1/1 differ: total omitted) |
| published | EX05 | A | empty | 1 of 1 | 0.55-0.64 | 0.27-0.38 | 0.39-0.75 | 4.65-4.71 | 0.59-0.64 | 5.81-7.04 (1/1 differ: total omitted) |
| published | EX05 | B | empty | 1 of 1 | 0.47-0.71 | 0.32-0.47 | 0.61-0.67 | 3.94-4.01 | 0.54-0.62 | 5.27-8.61 (1/1 differ: total omitted) |
| generated | LK05 | A | error | 100 of 100 | 0.21-0.23 | 0.21-0.23 | 0.21-0.23 | 0.30-0.43 | 0.30-0.34 | 1.09-1.19 |
| generated | LK05 | B | error | 100 of 100 | 0.21-0.23 | 0.23-0.28 | 0.22-0.26 | 0.36-0.42 | 0.33-0.39 | 1.36-1.43 |
| generated | LK05 | C | error | 100 of 100 | 0.48-0.66 | 0.41-0.67 | 0.45-0.64 | 1.65-1.99 | 1.56-1.64 | 2.11-2.65 |
| generated | VC03 | A | negative | 13 of 13 | 0.71-0.74 | 0.47-0.72 | 0.65-0.74 | 0.51-0.53 | 0.53-0.57 | 2.54-2.92 (13/13 differ: display) |
| generated | VC03 | B | negative | 13 of 13 | 0.67-0.71 | 0.43-0.70 | 0.66-0.69 | 0.51-0.58 | 0.55-0.59 | 2.20-2.36 (13/13 differ: display) |
| generated | VC03 | C | negative | 27 of 27 | 1.58-1.75 | 1.10-1.70 | 1.45-1.71 | 3.68-4.37 | 2.69-2.85 | 3.56-3.83 (27/27 differ: display) |
| generated | CM02 | A | negative | 40 of 40 | 0.19-0.21 | 0.18-0.21 | 0.18-0.20 | 0.65-0.79 | 0.71-0.76 | 0.89-0.96 (40/40 differ: result) |
| generated | CM02 | A | error | 4 of 4 | 0.18-0.20 | 0.19-0.22 | 0.17-0.20 | 0.41-0.50 | 0.39-0.42 | 0.70-0.91 (4/4 differ: status) |
| generated | CM02 | B | negative | 40 of 40 | 0.15-0.20 | 0.17-0.21 | 0.18-0.22 | 0.63-0.67 | 0.65-0.74 | 0.88-0.96 (40/40 differ: result) |
| generated | CM02 | B | error | 4 of 4 | 0.18-0.21 | 0.18-0.21 | 0.20-0.21 | 0.43-0.47 | 0.39-0.45 | 0.87-1.00 (4/4 differ: status) |
| generated | CM02 | C | negative | 44 of 44 | 0.67-0.84 | 0.56-0.77 | 0.47-0.92 | 3.06-3.47 | 3.40-3.52 | 1.24-1.46 (44/44 differ: result) |
| generated | EX04 | C | empty | 3 of 3 | 2.48-3.91 | 2.65-3.90 | 1.72-4.87 | 2.75-3.28 | 64.6-69.6 | 7.34-8.07 (3/3 differ: total omitted) |

### Slow requests (class full): requests over 10x the server's median for the case / samples; slowest request in ms

| pools | case | pass | rust-off | rust-on | rust-ord | js-builtin | js-sqlite-v2 | termbox |
|---|---|---|---|---|---|---|---|---|
| published | LK01 | A | 2/300; 8.27 | 3/300; 6.88 | 3/300; 7.59 | 3/300; 14.1 | 124/300; 177 | 4/300; 93.3 |
| published | LK03 | A | 0/300; 0.37 | 0/300; 0.41 | 0/300; 0.40 | 3/300; 9.08 | 1/300; 16.0 | 6/300; 38.0 |
| published | LK03 | B | 0/300; 0.42 | 0/300; 0.15 | 0/300; 0.45 | 0/300; 0.60 | 0/300; 0.82 | 1/300; 26.2 |
| published | LK04 | A | 3/300; 23.3 | 3/300; 23.4 | 3/300; 25.7 | 0/300; 61.7 | 0/300; 1.05 | 2/300; 70.4 |
| published | LK04 | B | 3/300; 26.1 | 0/300; 0.28 | 3/300; 22.4 | 0/300; 98.8 | 0/300; 0.65 | 0/300; 2.69 |
| published | LK04 | C | 1/300; 11.3 | 2/300; 10.9 | 1/300; 11.3 | 0/300; 91.6 | 0/300; 4.77 | 0/300; 7.18 |
| published | VC01 | A | 0/300; 2.15 | 0/300; 1.74 | 0/300; 2.16 | 3/300; 5.53 | 3/300; 5.58 | 4/300; 30.0 |
| published | VC02 | A | 0/300; 1.25 | 0/300; 1.14 | 0/300; 1.02 | 2/300; 4.58 | 0/300; 1.01 | 0/300; 3.14 |
| published | VC02 | B | 0/300; 1.00 | 0/300; 1.05 | 0/300; 1.04 | 1/300; 13.7 | 2/300; 4.78 | 0/300; 6.12 |
| published | VC02 | C | 15/300; 60.6 | 15/300; 62.0 | 16/300; 56.1 | 12/300; 56.2 | 11/300; 54.6 | 0/300; 10.7 |
| published | VC03 | C | 1/297; 16.6 | 0/297; 10.6 | 0/297; 11.2 | 0/297; 57.3 | 0/297; 6.88 | 0/297; 16.4 |
| published | SS01 | C | 0/300; 4.35 | 0/300; 4.15 | 0/300; 5.56 | 0/300; 2.86 | 0/300; 3.17 | 24/300; 55.5 |
| published | CM01 | A | 0/294; 0.39 | 0/294; 0.38 | 0/294; 0.37 | 0/294; 11.0 | 1/294; 8.95 | 0/294; 8.15 |
| published | FS01 | A | 3/264; 3.33 | 2/264; 4.08 | 3/264; 4.99 | 0/264; 11.9 | 0/264; 6.79 | 0/264; 5.27 |
| published | FS01 | B | 2/264; 3.23 | 0/264; 0.21 | 0/264; 2.70 | 0/264; 8.71 | 0/264; 7.68 | 0/264; 4.41 |
| published | FS01 | C | 3/276; 12.9 | 6/276; 23.9 | 7/276; 17.6 | 0/276; 42.9 | 0/276; 31.2 | 1/276; 47.2 |
| published | EX01 | A | 0/300; 9.81 | 0/300; 9.33 | 0/300; 18.0 | 3/300; 415 | 0/300; 35.2 | 2/300; 714 |
| published | EX01 | B | 0/300; 9.04 | 0/300; 9.88 | 0/300; 10.6 | 4/300; 449 | 0/300; 13.5 | 0/300; 90.3 |
| published | EX02 | A | 7/300; 9.70 | 12/300; 9.43 | 12/300; 10.2 | 2/300; 422 | 16/300; 12.5 | 4/300; 147 |
| published | EX02 | B | 11/300; 9.47 | 15/300; 8.90 | 8/300; 9.83 | 0/300; 46.1 | 18/300; 12.2 | 0/300; 61.3 |
| published | EX02 | C | 0/297; 11.9 | 0/297; 13.7 | 0/297; 14.1 | 0/297; 196 | 0/297; 26.6 | 1/297; 196 |
| published | EX03 | A | 1/300; 44.8 | 10/300; 162 | 2/300; 45.3 | 0/300; 43.3 | 0/300; 98.5 | 8/300; 630 |
| published | EX03 | B | 1/300; 41.4 | 0/300; 1.43 | 1/300; 42.2 | 1/300; 405 | 0/300; 103 | 9/300; 171 |
| published | EX03 | C | 0/300; 60.7 | 10/300; 120 | 0/300; 49.6 | 0/300; 489 | 0/300; 391 | 0/300; 292 |
| published | EX04 | A | 0/57; 103 | 0/57; 82.0 | 0/57; 99.0 | 9/57; 5965 | 0/57; 2157 | 6/57; 1650 |
| published | EX04 | B | 0/102; 102 | 4/102; 9.33 | 0/102; 102 | 9/102; 5888 | 0/102; 269 | 15/102; 223 |
| published | EX04 | C | 0/111; 150 | 0/111; 122 | 0/111; 165 | 6/111; 20019 | 0/111; 17118 | 0/111; 512 |
| published | EX05 | A | 0/240; 9.03 | 1/240; 7.04 | 3/240; 11.3 | 0/240; 834 | 9/240; 10.7 | 1/240; 82.3 |
| published | EX05 | B | 0/297; 9.57 | 7/297; 9.30 | 0/297; 10.6 | 34/297; 809 | 10/297; 12.1 | 0/297; 70.2 |
| published | EX05 | C | 0/279; 15.0 | 0/279; 13.3 | 0/279; 16.2 | 0/279; 6078 | 0/279; 22.4 | 0/279; 58.9 |
| published | EX06 | A | 4/57; 17.8 | 3/57; 11.0 | 3/57; 18.0 | 0/57; 695 | 0/57; 11.5 | 2/57; 97.5 |
| published | EX06 | B | 4/57; 16.4 | 2/57; 7.77 | 6/57; 17.4 | 26/57; 256 | 3/57; 9.26 | 0/57; 59.6 |
| published | EX06 | C | 0/57; 21.4 | 0/57; 12.8 | 0/57; 26.2 | 0/57; 1303 | 0/57; 22.8 | 1/57; 197 |
| published | EX07 | A | 6/300; 106 | 6/300; 115 | 6/300; 106 | 6/300; 746 | 6/300; 422 | 0/300; 113 |
| published | EX07 | B | 6/300; 96.3 | 0/300; 5.92 | 6/300; 110 | 58/300; 273 | 0/300; 67.8 | 0/300; 50.1 |
| published | EX07 | C | 0/300; 88.5 | 0/300; 142 | 0/300; 81.4 | 0/300; 1274 | 0/300; 671 | 0/300; 244 |
| published | EX08 | A | 0/300; 14.4 | 0/300; 13.9 | 0/300; 14.5 | 12/300; 823 | 15/300; 476 | 0/300; 23.1 |
| published | EX08 | B | 0/300; 14.7 | 0/300; 11.8 | 0/300; 14.5 | 4/300; 472 | 36/300; 216 | 0/300; 22.3 |
| published | EX08 | C | 3/300; 83.4 | 3/300; 76.9 | 3/300; 80.6 | 0/300; 1833 | 9/300; 2309 | 0/300; 38.8 |
| generated | LK02 | A | 0/300; 4.63 | 1/300; 7.55 | 0/300; 4.41 | 0/300; 3.57 | 1/300; 15.2 | 0/300; 12.4 |
| generated | LK03 | A | 0/300; 0.43 | 0/300; 0.46 | 0/300; 0.45 | 1/300; 5.05 | 0/300; 1.80 | 0/300; 13.5 |
| generated | LK04 | C | 1/300; 10.7 | 0/300; 9.27 | 0/300; 10.00 | 0/300; 92.6 | 0/300; 3.81 | 0/300; 4.11 |
| generated | VC01 | A | 0/300; 1.64 | 0/300; 1.70 | 0/300; 1.57 | 2/300; 5.05 | 1/300; 4.21 | 0/300; 2.96 |
| generated | VC01 | B | 0/300; 1.24 | 0/300; 1.22 | 0/300; 1.23 | 0/300; 0.61 | 1/300; 4.78 | 0/300; 1.92 |
| generated | VC01 | C | 0/300; 10.8 | 1/300; 15.0 | 0/300; 9.83 | 0/300; 5.67 | 0/300; 4.32 | 0/300; 5.68 |
| generated | VC02 | A | 0/300; 1.03 | 0/300; 1.18 | 0/300; 1.08 | 1/300; 5.72 | 2/300; 4.86 | 0/300; 2.16 |
| generated | VC02 | B | 0/300; 1.03 | 0/300; 1.09 | 0/300; 1.00 | 0/300; 0.60 | 1/300; 6.34 | 0/300; 1.93 |
| generated | VC03 | A | 0/261; 1.15 | 0/261; 1.09 | 0/261; 1.11 | 29/261; 15.5 | 0/261; 4.82 | 0/261; 2.88 |
| generated | VC03 | B | 0/261; 1.09 | 0/261; 1.09 | 0/261; 1.11 | 28/261; 15.3 | 0/261; 0.68 | 0/261; 2.40 |
| generated | SS01 | A | 0/300; 0.40 | 0/300; 0.38 | 0/300; 0.41 | 0/300; 0.74 | 1/300; 5.37 | 0/300; 2.16 |
| generated | CM01 | B | 0/300; 0.34 | 0/300; 0.39 | 0/300; 0.40 | 0/300; 4.59 | 1/300; 6.12 | 0/300; 1.25 |
| generated | CM01 | C | 0/300; 3.21 | 0/300; 4.32 | 0/300; 3.72 | 16/300; 441 | 0/300; 8.37 | 0/300; 3.16 |
| generated | FS01 | A | 11/300; 21.8 | 11/300; 15.6 | 11/300; 12.3 | 3/300; 76.8 | 3/300; 50.7 | 2/300; 11.4 |
| generated | FS01 | B | 11/300; 20.3 | 9/300; 15.3 | 11/300; 19.6 | 2/300; 70.4 | 3/300; 42.8 | 2/300; 12.3 |
| generated | EX01 | A | 0/300; 9.37 | 0/300; 9.15 | 4/300; 18.9 | 0/300; 47.9 | 4/300; 20.0 | 0/300; 113 |
| generated | EX01 | B | 0/300; 9.40 | 0/300; 8.90 | 3/300; 18.4 | 0/300; 48.5 | 5/300; 16.4 | 0/300; 74.1 |
| generated | EX02 | A | 6/300; 9.06 | 5/300; 8.98 | 15/300; 38.4 | 78/300; 736 | 15/300; 21.2 | 8/300; 92.7 |
| generated | EX02 | B | 4/300; 8.78 | 6/300; 8.53 | 17/300; 39.2 | 68/300; 156 | 15/300; 21.2 | 7/300; 78.8 |
| generated | EX02 | C | 0/300; 17.4 | 0/300; 17.3 | 0/300; 17.0 | 15/300; 3368 | 0/300; 24.0 | 0/300; 92.5 |
| generated | EX03 | A | 6/300; 76.0 | 10/300; 82.2 | 6/300; 89.6 | 12/300; 241 | 12/300; 255 | 0/300; 51.6 |
| generated | EX03 | B | 6/300; 80.9 | 0/300; 1.48 | 6/300; 78.2 | 12/300; 241 | 12/300; 252 | 2/300; 52.2 |
| generated | EX04 | A | 7/300; 20.8 | 8/300; 20.5 | 8/300; 21.0 | 23/300; 733 | 21/300; 179 | 3/300; 267 |
| generated | EX04 | B | 8/300; 24.6 | 3/300; 13.6 | 8/300; 25.2 | 24/300; 164 | 21/300; 179 | 3/300; 84.4 |
| generated | EX04 | C | 7/291; 134 | 6/291; 115 | 9/291; 138 | 57/291; 7833 | 9/291; 3093 | 5/291; 211 |
| generated | EX05 | A | 5/243; 8.59 | 5/243; 8.68 | 8/243; 41.3 | 0/243; 821 | 9/243; 25.3 | 6/243; 60.5 |
| generated | EX05 | B | 7/300; 9.69 | 10/300; 10.2 | 10/300; 41.3 | 74/300; 816 | 12/300; 24.9 | 6/300; 58.1 |
| generated | EX05 | C | 0/300; 12.3 | 0/300; 11.6 | 3/300; 34.1 | 9/300; 13164 | 0/300; 34.7 | 0/300; 38.7 |
| generated | EX06 | A | 13/240; 22.5 | 6/240; 12.0 | 14/240; 22.5 | 0/240; 660 | 3/240; 12.6 | 3/240; 103 |
| generated | EX06 | B | 12/300; 22.1 | 5/300; 10.4 | 16/300; 22.7 | 0/300; 782 | 3/300; 7.77 | 3/300; 48.8 |
| generated | EX06 | C | 0/300; 28.4 | 0/300; 18.4 | 0/300; 29.7 | 0/300; 1439 | 0/300; 19.6 | 1/300; 148 |
| generated | EX07 | A | 34/300; 519 | 36/300; 630 | 33/300; 536 | 9/300; 1729 | 54/300; 2672 | 4/300; 203 |
| generated | EX07 | B | 35/300; 506 | 0/300; 4.96 | 32/300; 508 | 94/300; 286 | 48/300; 205 | 3/300; 107 |
| generated | EX07 | C | 9/300; 651 | 9/300; 774 | 9/300; 668 | 0/300; 3315 | 9/300; 5614 | 0/300; 95.6 |
| generated | EX08 | A | 17/300; 68.4 | 17/300; 53.3 | 13/300; 46.8 | 32/300; 1177 | 17/300; 1212 | 2/300; 88.7 |
| generated | EX08 | B | 21/300; 70.3 | 17/300; 67.7 | 14/300; 49.8 | 3/300; 136 | 12/300; 236 | 2/300; 80.6 |
| generated | EX08 | C | 0/300; 43.3 | 1/300; 42.6 | 0/300; 42.2 | 2/300; 2136 | 2/300; 1261 | 0/300; 59.1 |

### Startup and memory (lowest-highest of 3 starts)

| server | startup s | memory after startup MiB | peak memory MiB | run seconds |
|---|---|---|---|---|
| rust-off | 9.90-10.0 | 4260-4264 | 4712-4768 | 22.0-22.2 |
| rust-on | 9.90-10.0 | 4257-4262 | 4739-4887 | 15.9-16.1 |
| rust-ord | 10.0-10.1 | 4260-4263 | 4721-4784 | 22.3-22.4 |
| js-builtin | 11.1 | 3018-3029 | 4364-4439 | 365-366 |
| js-sqlite-v2 | 4.20-4.30 | 695-708 | 2881-3304 | 122-125 |
| termbox | 3.90 | 933-971 | 6685-10186 | 58.0-70.4 |
