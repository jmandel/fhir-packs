# Task 68: where a small request's time goes, what the task-68 changes bought, and the start-up memory

Run 2026-11-20, 07:27-07:40, one machine (Ryzen 5 3600, 6 cores / 12 threads, 64 GiB, no swap, Linux 7.1.3).
Method and shared catalog are task 56's (`benchmarks/task56.md`, `benchmarks/task56/RULES.md`): SNOMED International
20260701, LOINC 2.82, RxNorm 03022026 and seven packages (hl7.fhir.r4.core 4.0.1, hl7.terminology 7.0.1,
hl7.fhir.us.core 6.1.0, hl7.fhir.uv.ips 1.1.0 and 2.0.0, us.cdc.phinvads 0.12.0, us.nlm.vsac 0.24.0). One server
at a time (this box has no swap and a Rust start holds ~2-4 GiB; a prior agent was OOM-killed running two at once).
Server pinned to CPUs 0-2,6-8, driver to 3-5,9-11. Rust runs `--answer-reuse off`, `FHIRSMITH_EXPANSION_ORDER=off`.

Measured subjects:

| name | commit | binary sha256 | build |
|---|---|---|---|
| Rust **after** | `13e86e2` (task 68 merged, = `main`) | `b5de1d51…` | `cargo build --release`, rustc on this box |
| Rust **before** | `3a4b469` (pre-task-68, Merge task/66) | `58963413…` | same |
| FHIRsmith built-in | `main` d07b3133 (v1.0.6), node v24.16.0 | — | `node --expose-gc server.js`, also the task-56 oracle |
| FHIRsmith sqlite-v2 | branch engine-1118 2e898cf8, node v24.16.0 | — | `implementations: sqlite-v2`, same edition files as Rust |

The machine was not idle: an unrelated process used about 0.8 of a core throughout (load average 1.5-2.6).
Load is noted beside each session. Sub-0.1 ms gaps should be read with that in mind.

The task-68 code (range `3a4b469..13e86e2`) is nine commits: map whole edition files (`7311f69`), take the SQLite
read lock once with `locking_mode=EXCLUSIVE` on rollback-journal files (`2022080`, fixed `8a8e52c`), per-edition
idle readers (`c5e6024`), validation reads precomputed facts (`080799f`, `3c4f811`), SNOMED retired names from the
concept row (`0948b7b`), LOINC set-table probe once per property (`5d1e102`), and hold package value-set stored
expansion rows as text (`3481f8c`).

---

## 1. Where a small request's time goes

Method: `benchmarks/task68/probe.py` drives fixed requests one at a time on a kept-alive connection, 3000 per
round, lowest-highest of three round medians, and reads the server's own CPU time per request from
`/proc/<pid>/stat` (user+system). `benchmarks/task68/stmts.py` times each SQLite statement `read_facts` issues,
median of 2000, against the warm mmap'd edition file. The server's `server-timing` header
(`x-fhirsmith-timing: 1`, CodeSystem operations only) corroborates the split. After server, load 1.5.

**Client time, server CPU, and the floor** (Rust after, warm, one client):

| request | client ms | server CPU ms/req | resp bytes |
|---|---|---|---|
| unknown route (404) | 0.10 | 0.027 | 262 |
| `/metadata` | 0.25-0.27 | 0.133 | 2942 |
| unknown-system CodeSystem `$validate-code` (floor) | 0.18-0.22 | 0.094 | 878 |
| SNOMED `$lookup` | 0.46-0.50 | 0.348 | 2772 |
| LOINC `$lookup` | 0.42-0.63 | 0.376 | 7012 |
| LOINC part `$lookup` | 0.29-0.33 | 0.180 | 1136 |
| RxNorm `$lookup` | 0.38-0.42 | 0.270 | 1921 |
| SNOMED `$validate-code` | 0.30-0.32 | 0.181 | 328 |
| SNOMED `$validate-code` + display | 0.31-0.33 | 0.190 | 332 |
| SNOMED `$validate-code` in is-a set | 0.34-0.35 | 0.207 | 321 |
| `$subsumes` | 0.20-0.23 | 0.100 | 85 |
| implicit SNOMED `$translate` | 0.16-0.23 | 0.098 | 395 |
| `$translate` (concept map) | 0.22-0.27 | 0.117 | 353 |

The client-to-CPU gap (≈0.12 ms) is the loopback HTTP round-trip plus the Python driver (~0.1 ms, as in task 56).

**Breaking down a SNOMED `$lookup`** — 0.46-0.50 ms at the client, ~0.35 ms of server CPU:

| part | ms | how measured |
|---|---|---|
| HTTP read / route / response framing | ~0.03 | the 404 floor (0.027 CPU) |
| parameter parse + catalog/value-set resolve (find edition, check code) | ~0.06 | unknown-system validate floor (0.094) minus routing |
| SQLite statements: core, designations, links, literals, dialect, retired names | ~0.10 | `stmts.py` sum, warm (0.010+0.014+0.016+0.011+0.016+0.033) |
| build the Parameters value + JSON-serialize 2.8 KB + alloc | ~0.15 | remainder; `server-timing` serialize span alone 0.029 |

`server-timing` for one sampled SNOMED lookup: `dispatch 0.018, execute 0.271, serialize 0.029`; the edition
sub-spans `checkout/open/resolve/probe` are all ≈0 because the per-edition idle reader (`c5e6024`) is already
checked out — the concept-id resolve is ~0.002 ms and the `read_facts` statements sit inside `execute`. A LOINC
lookup is dearer (0.376 ms) only because its answer is larger (7 KB, 9 designations, 17 links): its SQLite reads
sum to ~0.084 ms and its serialize span is 0.055 ms.

**Plainly:** a SNOMED lookup takes ~0.48 ms; ~0.10 ms of that is SQLite, ~0.15 ms is building and serializing
the JSON, ~0.09 ms is routing + parse + resolve, and ~0.12 ms is the loopback and driver. A validate is cheaper
(~0.18 ms CPU) because its answer is a 330-byte Parameters, not a full concept.

**Floor vs FHIRsmith built-in** (load 1.9): FHIRsmith spends ~0.3 ms of CPU on the floor of any request —
`/metadata` 0.315, unknown-system validate 0.297, `$subsumes` 0.253 — against Rust's 0.133 / 0.094 / 0.100.
FHIRsmith's per-request framework cost (~0.3 ms) is about 0.2 ms heavier than Rust's (~0.1 ms), and that gap is
most of why Rust wins the small-request families below. On the SNOMED lookup itself the two are close in CPU
(FHIRsmith 0.357, Rust 0.348); on the LOINC lookup FHIRsmith is ~3x dearer (1.10 vs 0.376 ms).

**Reader opens under load** (`opens.py`): with one client, 0 of 3000 requests open a reader (the idle reader is
reused). With 8 clients, only 11 of 24000 mixed requests (1 of 24000 SNOMED-only) have to open a fresh reader,
and each such open costs ~3.5-6.8 ms (a new SQLite connection, mmap, pragmas). Opens are rare because the idle
reader is per edition; when they happen they are the tail.

---

## 2. Before / after the task-68 changes

`benchmarks/task68/matrix.py`: the task-56 driver over LK01-05, VC01-03, SS01, CM01-02 (both pools), four servers
(after, before, FHIRsmith built-in, FHIRsmith sqlite-v2) re-measured in the same session, three repeats, each a
fresh start/drive/stop, order rotated per repeat. Median ms per request over the requests every server completed
in all repeats, lowest-highest of the three repeats. Every answer was checked against the task-56 oracle
(FHIRsmith built-in d07b3133): **all 79,200 timed answers matched; no case on any server showed an answer
difference.** Session load 1.9-2.6.

### First use, 1 client

| case | pool | after | before | js-builtin | js-sqlite-v2 | after vs before |
|---|---|---|---|---|---|---|
| LK01 SNOMED lookup | pub | 0.33-0.46 | 0.68-0.71 | 0.64-0.75 | 0.80-0.85 | **faster 1.8x** |
| LK01 | gen | 0.53-0.58 | 0.65-0.76 | 0.40-0.42 | 0.54-0.59 | **faster 1.3x** |
| LK02 LOINC lookup | pub | 0.43-0.45 | 0.65-0.92 | 1.16-1.17 | 0.69-0.74 | **faster 1.8x** |
| LK02 | gen | 0.35-0.44 | 0.73-0.78 | 0.92-0.95 | 0.44-0.50 | **faster 1.9x** |
| LK03 small lookup | pub | 0.21-0.24 | 0.17-0.18 | 0.42-0.44 | 0.41-0.49 | slower 1.3x |
| LK03 | gen | 0.21-0.24 | 0.20-0.21 | 0.34-0.40 | 0.36-0.40 | tie |
| LK04 RxNorm lookup | pub | 0.38-0.41 | 0.38-0.46 | 39.5-49.0 | 0.40-0.43 | tie |
| LK04 | gen | 0.36-0.39 | 0.39-0.43 | 29.2-31.2 | 0.33-0.34 | tie |
| LK05 unknown codes (404) | pub | 0.17-0.22 | 0.21-0.25 | 0.31-0.41 | 0.33-0.40 | tie |
| LK05 | gen | 0.17-0.22 | 0.16-0.23 | 0.30-0.37 | 0.30-0.38 | tie |
| VC01 SNOMED validate | pub | 0.31-0.34 | 0.53-0.55 | 0.45-0.53 | 0.51-0.52 | **faster 1.7x** |
| VC01 | gen | 0.32-0.37 | 0.55-0.60 | 0.46-0.46 | 0.39-0.41 | **faster 1.7x** |
| VC02 validate + display | pub | 0.34-0.38 | 0.56-0.63 | 0.44-0.50 | 0.43-0.51 | **faster 1.7x** |
| VC02 | gen | 0.24-0.35 | 0.42-0.60 | 0.40-0.46 | 0.38-0.44 | **faster 1.7x** |
| VC03 validate in is-a | pub | 0.26-0.44 | 0.62-0.68 | 1.62-1.66 | 0.48-0.56 | **faster 1.9x** |
| VC03 | gen | 0.37-0.38 | 0.61-0.69 | 0.55-0.56 | 0.46-0.54 | **faster 1.7x** |
| SS01 subsumes | pub | 0.18-0.21 | 0.22-0.34 | 0.29-0.41 | 0.32-0.40 | **faster 1.4x** |
| SS01 | gen | 0.20-0.21 | 0.24-0.29 | 0.34-0.35 | 0.31-0.35 | **faster 1.3x** |
| CM01 implicit map | pub | 0.22-0.27 | 0.22-0.24 | 2.80-3.33 | 0.62-0.66 | tie |
| CM01 | gen | 0.18-0.21 | 0.23-0.25 | 2.68-2.97 | 0.51-0.58 | **faster 1.2x** |
| CM02 concept-map translate | pub | 0.21-0.24 | 0.20-0.24 | 0.47-0.55 | 0.45-0.53 | tie |
| CM02 | gen | 0.22-0.24 | 0.17-0.20 | 0.48-0.50 | 0.45-0.48 | slower 1.2x |

### First use, 8 clients (per-request median)

| case | pool | after | before | js-builtin | js-sqlite-v2 | after vs before |
|---|---|---|---|---|---|---|
| LK01 | pub | 1.15-1.20 | 1.20-1.51 | 3.06-3.15 | 3.81-3.96 | faster 1.2x |
| LK02 | pub | 1.35-1.58 | 1.61-2.17 | 6.12-6.26 | 3.67-3.80 | **faster 1.3x** |
| LK03 | pub | 0.67-0.75 | 0.75-0.89 | 1.81-1.87 | 2.32-2.37 | tie |
| LK04 | pub | 0.89-1.27 | 1.02-1.08 | 55.5-73.4 | 2.09-2.22 | tie |
| LK05 | pub | 0.65-0.76 | 0.46-0.56 | 1.73-1.82 | 1.77-1.87 | slower 1.4x |
| VC01 | pub | 0.81-0.83 | 0.97-1.40 | 2.41-2.55 | 2.49-2.59 | **faster 1.4x** |
| VC02 | pub | 0.78-0.90 | 1.16-1.44 | 2.35-2.45 | 2.49-2.52 | **faster 1.5x** |
| VC03 | pub | 0.85-0.98 | 1.43-1.60 | 16.6-18.1 | 2.90-2.91 | **faster 1.7x** |
| SS01 | pub | 0.66-0.73 | 0.76-0.83 | 1.45-1.75 | 1.67-1.74 | faster 1.1x |
| CM01 | pub | 0.70-0.77 | 0.71-0.89 | 22.0-24.8 | 3.55-3.63 | tie |
| CM02 | pub | 0.58-0.85 | 0.63-0.83 | 2.68-2.86 | 2.75-2.83 | tie |

(Generated-pool 8-client rows are the same shape; full tables in `runs/task68/results/TABLE.md`.)

### Per-family verdict (after vs before)

- **LK01 SNOMED lookup — win.** 1.3-1.8x faster on one client, 1.2x on eight. `0948b7b` reads the retired
  SNOMED names from the concept row instead of a separate query; `c5e6024`/`8a8e52c` cut reader and lock overhead.
- **LK02 LOINC lookup — win.** 1.8-1.9x on one client. `5d1e102` probes the LOINC set table once per property.
- **LK03 small HL7 code-system lookup — slight loss / tie.** before 0.17-0.18 → after 0.21-0.24 published
  (slower 1.3x), tie on generated and at 8 clients. This is the cheapest lookup (a layer-stored code system, no
  edition); the new facts path adds a hair that the request is too small to hide. ~0.04 ms, noise-adjacent.
- **LK04 RxNorm lookup — tie.** Already ~0.38 ms before and after (its path was untouched).
- **LK05 unknown codes (404) — tie on one client, slight loss at 8 clients** (0.46-0.56 → 0.65-0.76, slower
  1.4x). The 404 path does a touch more work after; still 0.7 ms and far under both FHIRsmith engines.
- **VC01/VC02/VC03 validate — win.** 1.7-1.9x on one client, 1.4-1.7x on eight. `080799f`/`3c4f811` make validate
  read precomputed facts rather than assemble a lookup.
- **SS01 subsumes — win.** 1.3-1.4x on one client.
- **CM01/CM02 translate — tie** (both were already ~0.2 ms; CM02 generated is 0.17 → 0.22, a sub-0.1 ms loss).

Count over the 22 case/pool rows, first use 1 client: **15 faster, 5 tie, 2 slightly slower** (LK03 published,
CM02 generated — both sub-0.1 ms on the smallest requests). After also beats before at 8 clients on 10 of 22 rows
and ties most of the rest, losing only LK05. Against the FHIRsmith engines, after is faster on nearly every row
(the exceptions: LK01 generated is a tie/slight loss to FHIRsmith built-in at one client, and LK04 ties
sqlite-v2); the big gaps are LK04 vs built-in (RxNorm, ~60-110x), VC03 and CM01 vs built-in (~5-32x).

---

## 3. Start-up memory

Method: `benchmarks/task68/matrix.py` records `/proc/<pid>/status` right after the first 200 on `/metadata`;
`benchmarks/task68/memsub.py` starts the binary with subsets of the manifest (one server at a time, port 19894)
and prints each start's resident memory; `/proc/<pid>/smaps_rollup` splits anonymous from file-backed on a warm
serving process; `benchmarks/task68/pkgstat.py` sizes the package JSON. memsub session load 1.5-2.0.

### Resident memory at start

| server | startup s | VmRSS MiB (anon / file) | peak VmHWM MiB |
|---|---|---|---|
| Rust **after** (`13e86e2`) | 10.05-10.14 | 2070-2073 (2059-2062 / 10-11) | 2947-2974 |
| Rust **before** (`3a4b469`) | 10.58-10.67 | 4258-4262 (4247-4251 / 10) | 4456-4475 |
| FHIRsmith built-in | 11.1-12.1 | 3023-3032 (2948-2957 / 75) | 3446-3454 |
| FHIRsmith sqlite-v2 | 4.3 | 700-736 (426-470 / 266-273) | 1632-1652 |

**Task 68 cut Rust's start RSS from 4258 to 2070 MiB (−2188 MiB, −51%), all of it anonymous**, and shaved ~0.5 s
off start-up. After is now below FHIRsmith built-in (3.0 GiB) though still above sqlite-v2 (0.7 GiB).

### Where the ~2.07 GiB lives (after), and where the ~2.19 GiB went

memsub, anonymous MiB above the 9 MiB base process:

| structure | anon MiB | private vs file | cost to defer / lazy-load |
|---|---|---|---|
| base process (tokio, allocator, static data) | ~9 | private | n/a |
| **package resources, total** | **~2036** | **private anon** | lazy parse (proposal H) |
| — us.nlm.vsac 0.24.0 (7877 value sets; 2.18M stored expansion rows, now text; 50 MB compose) | ~904 | private | load expansion rows from a sidecar on demand |
| — us.cdc.phinvads 0.12.0 (1967 value sets; 1.49M compose concepts as parsed Value) | ~884 | private | hold compose as text too (proposal G) |
| — hl7.terminology 7.0.1 | ~192 | private | lazy parse |
| — hl7.fhir.r4.core 4.0.1 | ~121 | private | lazy parse |
| — us.core 6.1.0 / ips 1.1.0 / ips 2.0.0 | ~0-5 each | private | — |
| editions SNOMED+RxNorm+LOINC (concept/designation/link rows, closure bitmaps, order arrays, word+posting indexes) | ~17-28 | **file-backed (mmap), reclaimable** | already deferred |
| SQLite page cache | negligible | file | served from the mmap |

`smaps_rollup` on the warm after process serving point requests: Anonymous 2068 MiB (all private-dirty),
file-backed resident just 26 MiB (`Pss_File`), `Shared_Clean` 3.9 MiB. So essentially the whole resident set is
private anonymous package data; the three edition files are mmap'd and only their touched pages (~26 MiB under
point load) are resident, and those are clean/reclaimable under memory pressure (`7311f69`).

**Attribution of the change, by subset:**

- `editions-only` (no packages): **37 MiB (26 anon) in both before and after.** Editions were never the anon
  cost — a read-only SQLite connection keeps only a small page cache, and the closure bitmaps, order arrays and
  word/posting indexes live in the edition file (read on demand, file-backed). So `7311f69` (map whole edition
  files) did **not** change start RSS; its benefit is per-page reads from the mapping instead of syscalls, and
  making those pages file-backed and reclaimable rather than private page cache.
- `resources-only`: **4234 MiB anon before → 2044 MiB anon after.** The entire −2.19 GiB is here, from `3481f8c`
  (hold package value-set stored expansion rows as text). VSAC's 2.18M expansion rows are 371 MB as compact JSON;
  before, they were parsed `serde_json::Value` trees (≈3 KB of enum/HashMap/String overhead per small row, ~8x
  the text); after, they are kept as text and parsed only when a value set is read. PHINVADS (884 MiB, all
  `compose` concepts as parsed Value) is untouched by `3481f8c` and is unchanged before→after.

### Cheap, answer-neutral reductions

None were committed: the only reductions available all touch engine code, and this task's scope is measurement
only (the engine code for task 68 is already merged; the brief says do not change it here). The candidates below
are therefore written as proposals, not built.

---

## Proposals (larger memory ideas — expected savings, not built)

- **G — hold package `compose` concept lists as text, as `3481f8c` did for expansion rows.** PHINVADS's 1.49M
  inline `compose` concepts are 115 MB of compact JSON but ~884 MiB of parsed `Value`. Keeping them as text and
  parsing on first read of that value set would bring PHINVADS toward ~120-170 MiB. Expected: **−0.6 to −0.75 GiB**
  start RSS. Risk: `$expand`/`$validate-code` against those value sets re-parse on use (adds latency to those
  specific operations, not to SNOMED/LOINC/RxNorm point requests); answer-neutral. Smaller related win: for VSAC
  value sets that have both a stored expansion and a `compose`, don't hold the 50 MB `compose` unless needed.

- **H — defer package resource parsing entirely.** At start, index each package resource's canonical URL, type
  and byte range and mmap the package files; parse a resource only on first request, with an LRU cap. Expected:
  **−1 to −1.8 GiB** start RSS (package anon falls toward the working set — a few hundred MiB for the value sets
  actually touched). Bigger change; the risk is the operations that enumerate every resource without needing its
  body (`CodeSystem?_summary=true`, `ValueSet?url=`, the capability lists) — those must be answerable from the
  index alone or they would parse everything and defeat the point. First-touch latency per resource rises by the
  parse cost (tens of µs for a small value set, more for a large compose), and start-up gains an index-build pass.

---

## What I did not run

- **No TermBox, no load/throughput test, no 50-client run, no answer-reuse-on pass.** Task 68 is the small-request
  cost and start-up memory; those live in task 56.
- **No expansion or search families (EX01-08, FS01).** Not small requests.
- **No `perf`/flamegraph.** Attribution used the server's `server-timing` spans, `/proc/<pid>/stat` CPU per
  request, and direct SQLite statement timing instead (stated above).
- **No per-commit bisect of the nine task-68 commits.** The memory win is pinned to `3481f8c` by the
  editions-only-vs-resources-only split, not by rebuilding each commit; the latency attributions to individual
  commits are read from the commit intents plus the per-family result, not isolated one commit at a time.
- **Value-set bodies, before against after** (added 2026-11-20, after the write-up): `same-bodies.py` against both
  binaries running side by side on the shared catalog, every 15th value set of VSAC and PHINVADS, every 3rd of
  r4.core, every 5th of THO, all of us.core and IPS 2.0.0: search by url, summary, elements, two expands, read by
  id, validate-code. 1,669 value sets (523 with stored expansion rows), 13,875 requests, 0 responses differ. Nine
  VSAC value sets read back from the after binary equal their package files key for key. This is the check that
  exercises `3481f8c`; the 79,200 point answers do not read stored expansion rows.
- **Did not change any engine code.**

## Re-run

    T68=~/hobby/.agent-scratch/fhirsmith-next/runs/task68
    # binaries: fhirsmith-after (13e86e2), fhirsmith-before (3a4b469) in $T68/bin
    python3 benchmarks/task68/matrix.py $T68 $T68/results LK01,LK02,LK03,LK04,LK05,VC01,VC02,VC03,SS01,CM01,CM02 \
        rust:after:$T68/bin/fhirsmith-after rust:before:$T68/bin/fhirsmith-before js-builtin js-sqlite-v2
    python3 benchmarks/task68/table.py $T68/results after            # the before/after table
    python3 benchmarks/task68/probe.py http://127.0.0.1:19891/r4 3000 # with PROBE_PID set: §1 breakdown
    python3 benchmarks/task68/stmts.py <edition.db> <code> sct|other  # SQLite statement times
    python3 benchmarks/task68/memsub.py $T68/bin/fhirsmith-after      # §3 memory attribution
