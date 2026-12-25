# Task 112: performance after the parity tasks 97-111, and fixes

Run 2026-11-25, 12:40-15:45, one machine (Ryzen 5 3600, 6 cores / 12 threads, 62 GiB, no swap, Linux 7.1.3).
Rules, case list and driver were committed before the first timed request (`benchmarks/task112/RULES.md`,
commit `db7a23f`) and not changed afterwards. Every timed step held the heavy-run lock; one server at a time,
server on CPUs 0-2,6-8, driver on 3-5,9-11. Machine state, recorded before each start (`results/*/…info.json`):
load average 1.8-3.6; one unrelated process (`bun drive.ts install-shim`, 10 days old) used about 0.9 of a core
throughout, unpinned, as in task 56; the detached VSAC crawl (`vsac_snapshot.py`, network only) and an old task 109
JS server (`js_net.py`, idle) were also running. Sub-0.1 ms differences between two sessions are not findings
(see "noise" below).

Times are milliseconds per request seen by the client, median over the same requests on every server,
lowest-highest of three fresh starts. Overlapping ranges are a tie. Full generated tables:
`benchmarks/task112/tables/` (`A-base`: Rust now, Rust before the parity tasks, both JS servers; `A-fix6`: Rust now
against Rust with this task's fixes, same session; `A-vsac6`: the same with a VSAC snapshot; `C-base`, `C-fix`: OMOP
and UNII).

## Servers and data

| name | what |
|---|---|
| rust-now | `main` 037294c, sha256 `6a3d666f…` |
| rust-96 | task 96 gate binary (`task96/server-coord`, sha256 `1a237cc5…`), main before tasks 97-111 |
| rust-fix | branch `task112-performance` (gate binary `server-g2`, sha256 `242240d3…`) |
| js-main | FHIRsmith upstream main fdb43e97, built-in providers (the oracle) |
| js-405 | FHIRsmith PR #405 branch 8357c618 (sqlite-v2 engine, same tx-terminology/1 files as Rust) |

All Rust runs: `--answer-reuse off`, FHIRsmith order off, `"hgvs_validation_url": null`. Catalog A is task 56's
(SNOMED CT International 20260701, LOINC 2.82, RxNorm 03022026, seven packages) on tx-terminology/1 files;
catalog C is OMOP (189-concept CI subset) and UNII (154,561 concepts). The JS servers needed a first start of 15 min
each to build their package caches (`.valuesets-2.db` for us.nlm.vsac); the timed starts used those caches.

## In plain terms

**Rust now against Rust before the parity work (same session, same files).** Lookups, validations, subsumption,
maps and the task 56 expansions are unchanged within noise: a SNOMED CT lookup takes 0.42-0.60 ms now and
0.37-0.51 ms before, a VSAC expansion with a text filter 12.7-20.3 ms against 13.6-18.0 ms. What did get slower:

- **Search by url**: `ValueSet?url=<url>&_count=10` (FS01) went from 0.24-0.29 ms to 5.8-6.1 ms, and a whole VSAC
  value set by url (VR01) from 0.30-0.33 ms to 6.9-7.0 ms. Task 111's search (`7837f49`) matched every one of the
  13,188 value sets against each request. Fixed: 0.31-0.35 ms and 0.45-0.48 ms.
- **Implicit SNOMED CT value sets**: `$expand?url=…?fhir_vs=isa/<concept>&count=0` (EE03) 0.22-0.23 ms -> 0.54-0.66
  ms; a validate-code against an is-a value set (VC03) 0.36-0.42 -> 0.52-0.53 ms. Task 111 (`92a4910`) gave these
  value sets FHIRsmith's description, which names the concept's display, and found it with a full `$lookup` on every
  resolution, though only `includeDefinition` lists it. Fixed: EE03 0.25-0.33 ms, VC03 0.40-0.45 ms.
- **`$translate` with a map url and an R4 `target` (CM01, CM02) now answers 404 on every request**, where both JS
  servers and Rust before answer 200 with the translation (an answer regression, not a speed one; not changed here,
  see "Decisions").
- Small, not fixed: a 10-entry `$batch-validate-code` 0.44-0.60 -> 0.64-0.70 ms, `$translate` without a map url
  0.19-0.24 -> 0.23-0.27 ms, TerminologyCapabilities 4.6 -> 7.4 ms (ab loop; 8.2-13.7 ms in the matrix, JS 5.9-8.6
  ms). Profiles show no single cause (more parity work per request).

**Rust against the JS servers (catalog A, one client, first use).** Rust is faster on almost every case whose
answers agree: a LOINC lookup 0.53-0.64 ms against 0.70-0.71 (js-405) and 1.11-2.14 (js-main); an RxNorm lookup ties
js-405 (0.41-0.45 / 0.37-0.42) and is 80x faster than js-main (27-42 ms); a VSAC text-filter expansion (EX04,
published) 12.7-20.3 ms against 177-191 and 274-283 ms; a text search over 2-3 systems (EX07) 5.5-6.1 ms against
17.7-18.7 and 84-90 ms. New cases: `$translate` found without a map 0.23-0.27 ms against 0.58-0.68 ms; a 50-entry
batch validate 2.45-2.53 ms against 3.79-4.56 ms; OMOP lookups 0.30-0.34 ms against 1.45-2.21 ms; UNII lookups
0.30-0.37 ms against 47-60 ms and UNII validate 0.28-0.31 ms against 97-116 ms (both JS servers read UNII without an
index on the code, by the times). Where Rust is slower than a JS server, on main before the fixes: FS01 and VR01
(above, fixed); a value set text search (`ValueSet?text=<word>`, SR03) 715-790 ms against 408-434 ms (fixed:
25-28 ms); is-a pages with designations or `displayLanguage=en-GB` (EE01, EE02) 2.5-4.9 ms against 1.1-1.9 ms on
js-405 (answers differ: truncated pages with FHIRsmith order off, so no verdict; not investigated further); the
RxNorm property-filter pages of the generated pool (EX06) 0.94-0.97 ms against 0.59-0.60 (known from task 56,
answers differ).

**Waiting behind heavy requests (8 clients sending one kind, one client sending LOINC lookups; 15 s, three
starts each).** Behind 8 clients running `ValueSet?text=<word>` searches, a 0.5 ms LOINC lookup waited 761-807 ms
(median) on main, 27-32 ms with the fixes (slowest 1.2 s -> 0.23-0.35 s; searches done in 15 s 74 -> 1,297-1,402).
Behind 8 clients searching by url, the lookup took 5.7 ms on main and 1.4 ms with the fixes. Behind 8 clients
running 25 ms VSAC expansions it takes 0.72-0.81 ms on both (`logs/behind.txt`).

**Start-up and memory, catalog A (three starts each).**

| | start s | resident at start, MiB (anonymous) | anonymous after the workload, MiB |
|---|---|---|---|
| rust-now | 10.0-10.3 | 2,062-2,080 | 2,252-2,368 |
| rust-fix | 3.8-3.9 | 1,070-1,085 | 1,815-2,038 |
| rust-now + VSAC snapshot (7,877 versions) | 15.9-16.2 | 2,884-2,885 | 3,097-3,177 |
| rust-fix + VSAC snapshot | 4.4 | 1,121-1,175 | 1,674-1,850 |
| js-main | 12.1-13.2 | 2,544-3,152 | 3,382-3,403 |
| js-405 | 8.1 | 1,760-2,290 | 3,574-4,094 |

The VSAC snapshot cost 6 s and 823 MiB at start on main; with the fixes it costs 0.5 s and 50-90 MiB. Alone (no
other content) the snapshot took 6.1 s and 869 MiB, now 0.6 s and 319 MiB. Catalog C (OMOP, UNII) is unchanged at
760 MiB; its start went from 2.1 s to 1.2 s. (Peak resident memory, 4.1-6.2 GiB on every Rust run, is mostly the
page cache of the mapped edition files.) JS with a VSAC snapshot was not measured: the JS VSAC provider needs a
synced database, not set up here.

## Fixes (branch `task112-performance`)

1. `8ef7ae8` **Package value sets held as text, rows left in the file, files read in parallel.** Measured first
   (exploratory build, seeded snapshot alone): of the 859 MiB, the expansion rows kept as text were 353 MiB, the
   parsed composes 355 MiB, the rest 105 MiB. An installed ValueSet now keeps its metadata parsed and its definition
   (resource with compose, without rows) as JSON text, parsed when a request needs the compose; a search that matches
   resource text reads that text as it is. The expansion rows of a value set that also has a compose stay in the
   package file and are not parsed at start (only a read of the whole resource needs them; the file is checked by
   length and mtime and re-read). Load needs of a compose (imports, costly filters, include systems) are noted once.
   Package files and the snapshot digest are read on up to eight threads, in file order. Skipping the rows also
   removed most of the allocation churn: parsing them only to drop them had left ~400 MiB of fragmented heap.
   Applies to every package, not only VSAC: catalog A start 10.2 s / 2,084 MiB -> 3.8 s / 1,084 MiB.
2. `871ad46` **Search**: a search by `url` (and a code system search by `system`), which every provider matches
   exactly, reads the url index; sort keys are made once per hit, not per comparison; a `%literal%` LIKE (what every
   database search parameter builds) is an ASCII case-insensitive substring search compiled once per thread instead of
   a char-by-char matcher over a `Vec<char>` of every resource's text. FS01 6.5 -> 0.3 ms, VR01 6.8 -> 0.5 ms,
   SR01 18.5-19.0 -> 11.5-11.9 ms, SR02 (all value sets sorted by name) 58-59 -> 41 ms, SR03 770-791 -> 27-28 ms.
3. `2e7c444` **Implicit SNOMED CT value sets**: the description that names a display is made only
   when an expansion lists the definition (same lookup, same text). EE03 0.47-0.53 -> 0.25-0.33 ms, VC03 0.48-0.54 ->
   0.40-0.45 ms. Checked byte for byte on six `includeDefinition` expansions (isa, refset, ECL, displayLanguage).
4. `b94278a` **Most recently used definitions stay parsed** (16 MiB of their text; weak reference per value set, so the bounded
   list alone decides the memory). Needed because of fix 1: a VSAC value set with 800 KB of compose took 3 ms to
   parse per expansion (EX04 published, repeated loop: 26.7 ms main, 31.9 ms text only, 26.8 ms with the list). In the
   timed matrix EX04 first use ties main (published 19.5-25.3 against 19.5-22.6; generated 1.2-1.3 against 1.1, a
   0.1 ms parse of a 19 KB compose on first use).

Micro-experiments are `task112/scripts/ab.sh` loops (one server, one connection, server CPU per request from
`/proc`), `profile.sh` (perf), the exploratory memory build (`task112/exp/exp-memory.patch`, not committed) and a
parse counter build (one definition parse per EX04 request, 19 KB generated / 809 KB published).

Noise: in the A-fix6 session LK02, LK04 and SS01 came out 0.04-0.1 ms slower on rust-fix; in the earlier A-fix
session (same code but fix 4) they tied, and three alternated 4 s loops of each binary give LK02 0.474-0.528 ms (main)
against 0.479-0.524 ms (fix), SS01 0.230-0.246 against 0.218-0.257, LK04 0.499-0.529 against 0.501-0.511: tie.

## Answers

Every timed answer was compared with the js-main oracle (summaries per RULES.md); every other server's answers were
also captured untimed first (`task112/oracle/ans-*.json`). Rust now against the oracle, by case (requests in L+L2):

- CM01 194/200 and 200/200, CM02 170/200 and 112/200: status 404 against 200 (new since task 96, below).
- Known from task 56, unchanged: EX01/EX05/EX06 truncated pages (order off), EX02 `generalizes`, FS01 totals.
- EX07 (text search over 2-3 systems) 87 and 72 of 200: the oracle moved since task 56 (`runs/task56/final.json`);
  Rust and js-405 give the same answers and differ from upstream main alike.
- New cases: SR01 10/200, SR03 39/200 totals one lower than JS (js-405 agrees with main); SR02 200/200 total 13,188
  against 13,897 for a search with no criterion but `_sort`; MD01 lists no system-level operations (decided,
  task 111); MD02 lists six bundled code systems the JS configuration does not load (configuration); LP02 67/200
  `normalForm`/`normalFormTerse` of primitive concepts (Rust and js-405 give the concept, upstream main the
  defining relationships); EE01/EE02 truncated pages (order off).
- OMOP and UNII: 0 differences on Rust and js-405.
- With the fixes: 0 of 10,234 summaries differ from rust-now (fix 2 and fix 4 binaries); replay and official below.

CM01 repro (any catalog with SNOMED CT; R = Rust base):

    curl -s "$R/ConceptMap/\$translate?url=http%3A%2F%2Fhl7.org%2Ffhir%2FConceptMap%2Fsc-medicationdispense-status&system=http%3A%2F%2Fterminology.hl7.org%2FCodeSystem%2Fmedicationdispense-status&code=on-hold&target=http%3A%2F%2Fhl7.org%2Ffhir%2Fresource-status"
    # Rust now: 404 "The value set 'http://hl7.org/fhir/resource-status', which is the targetScope parameter, could not be found ..."
    # js-main, js-405, Rust before task 107: 200, match suspended
    # with targetsystem= instead of target=: 200 on Rust too

## Gate (binary `server-g2`, sha256 `242240d3…`)

fmt clean; clippy `-D warnings` clean; tests 333 passed, 0 failed; R4 replay 0 of 3,534 differ vs
`task111/replay/task111-coord` (`task112/replay/task112-g2`); official R4 1,844 passed / 8 failed, R5 1,860 / 8, no
per-test change vs `task111/official/coord` (`task112/official/g2`); coverage probe 1,138 of 1,156 identical before
(`task111/server-coord`) and after (`task112/cov/g2-*`).

## Verified by running, and inferred

Run: every number above. Inferred: the cause attributions for the small regressions not fixed (batch validate,
translate, TerminologyCapabilities: from flat profiles, no isolating experiment); that JS's UNII slowness is a
missing index (from the times only).

## Re-run

    S=~/hobby/.agent-scratch/fhirsmith-next/task112       # catA/, catC/ (setup: benchmarks/format1/setup.sh + task112/scripts)
    python3 benchmarks/task112/cases.py $S/catA/manifest-shared-t1.json benchmarks/task56/lists.json.gz OMOP UNII $S/lists-new.json
    $S/scripts/oracle.sh                                  # js-main oracle (A, C), untimed answers of the others
    $S/scripts/timing.sh A-base $S/oracle/final-a.json rust:rust-now:…:manifest=… rust:rust-96:… js-main js-405
    python3 benchmarks/task68/table.py $S/results/A-base rust-now
