# Speed and memory on the tx-terminology/1 edition files

Run 2026-11-22, 09:36-10:18, one machine (Ryzen 5 3600, 6 cores / 12 threads, 62 GiB, no swap). Each step held the
heavy-run lock (`~/hobby/.agent-scratch/fhirsmith-next/heavy.lock`) for its whole length, so no build, test or
server of another agent ran; one server at a time. The machine was not shown to be otherwise idle: load average
before each cell was 1.9-2.6 for the driver tables and up to 6.5 before the 50-client cells (the previous cell's
load). By rule 8 of [docs/measurement-rules.md](../docs/measurement-rules.md) these numbers are provisional.

## What was compared

| name | binary | edition files |
|---|---|---|
| Rust new | release build of `477f3a9` (main with the tx-terminology/1 reader), sha256 `08611e4c…` | `editions-t1/sct-intl-20260701.db`, `loinc-2.82.db`, `rxnorm-03022026.db` (EX04 at 50 clients also `sct-us-20250901.db`) |
| Rust old | `format1/bin/v5-main-edefc1a` (main before the format change, last v5 reader), sha256 `43a71fec…` (the status-81 binary) | the v5 files of the same releases: `runs/task56/manifest-shared.json` |
| JS | FHIRsmith `redesign/405` engine, `engine-pr-fixes/cut-spike` `b0cea4fa`, Node 24.16.0 | the same tx-terminology/1 files as Rust new |

The Rust old binary and its v5 files could still be run, so every "old" number below is re-measured in this session,
not copied. Numbers marked **recorded** are copied from earlier documents and were not re-run.

Both Rust servers: seven packages (hl7.fhir.r4.core 4.0.1, hl7.terminology 7.0.1, us.core 6.1.0, IPS 1.1.0 and 2.0.0,
PHIN VADS 0.12.0, VSAC 0.24.0), `--answer-reuse off`, `FHIRSMITH_EXPANSION_ORDER=off`, server on CPUs 0-2,6-8, driver on
3-5,9-11. JS: same packages as `npm:` sources, task 56's configuration (`benchmarks/task68/start-js.sh sqlite-v2-t1`).
The Rust new binary used for timing is the `target-85` build after `cargo test --release --all-targets` (same `src/`
as the status binary `e57331ca…`, which differs only in how cargo built it); the status binary was probed once more
(table below) and gives the same per-request CPU.

## Plain statements

- A SNOMED CT `$lookup` takes 0.45-0.49 ms on the new files and 0.47-0.51 ms on the old (server CPU 0.33 and
  0.34 ms per request); recorded 2026-11-20 (task 68, `13e86e2`, v5): 0.46-0.50 ms.
- A LOINC `$lookup` takes 0.44-0.46 ms new, 0.43-0.49 ms old; an RxNorm `$lookup` 0.43-0.45 ms new, 0.42-0.44 ms old.
- A SNOMED CT `$validate-code` takes 0.33-0.34 ms new, 0.31-0.36 ms old; with display 0.31-0.35 / 0.33-0.36 ms;
  in an is-a value set 0.37-0.40 / 0.38-0.39 ms. `$subsumes` 0.22-0.24 / 0.19-0.23 ms.
- The implicit SNOMED CT map (`$translate` with `fhir_cm=900000000000526001`) is slower: 0.30-0.34 ms new against
  0.26-0.28 ms old, server CPU 0.19-0.20 ms against 0.14 ms (two separate starts of each). This is the one small
  request that regressed beyond noise; see "Where the time goes" below.
- Over the 40 case/pool rows of the task 56 driver at one client, first use: new and old tie on 30 (ranges
  overlap), new is faster on 6 (EX03 and EX07 text searches and EX08, both pools, 1.13-1.51x) and slower on 4: CM01
  on both pools (1.25x, the map above), LK03 published (0.23-0.26 against 0.20-0.22 ms) and EX01 generated
  (0.99-1.15 against 0.87-0.97 ms). At 8 clients: 30 ties, new faster on 7, slower on 3 (LK05 published 0.61-0.79
  against 0.34-0.60 ms, CM01 published, FS01 generated 1.11-1.18 against 0.96-1.06 ms).
- A VSAC value set expansion with a text filter (EX04), 50 clients, 15 s, every answer digest-checked: published pool
  p95 453-488 ms new, 433-465 ms old (tie); generated pool p95 52.5-55.0 ms new, 52.5-57.0 ms old (tie). Recorded
  2026-11-18 for `d9f7a20` on v5 files: 568.5-581.4 ms and 75.1-78.6 ms; the newer binaries are faster on both
  formats, so the gain is from code merged since, not from the format.
- At one client, first use, an EX04 expansion takes 17.8-22.5 ms new and 20.1-21.4 ms old (published); recorded
  16.5-18.7 ms (task 56, `2d36b83`).
- Start: the new server answers after 11.0-12.4 s holding 2,063-2,064 MiB (2,051-2,052 anonymous); the old after
  10.8-12.2 s with 2,064-2,065 MiB. Recorded (task 68, `13e86e2`): 10.05-10.14 s, 2,070-2,073 MiB. The file format
  does not change start memory: almost all of it is the parsed packages (task 68, section 3).
- The JS engine on the same files, one client, first use: slower than Rust new on 36 of 40 rows (1.09-15x), tied on
  2 (LK04 and EX05 published), faster on 2 (LK04 generated 1.08x; EX06 generated 1.74x, where the answers differ
  from the oracle on Rust's side); at 8 clients Rust new is faster on 39 rows (1.5-55x), and slower on EX06
  generated. Its start holds 2,225-2,736 MiB, against 700-736 MiB recorded for the older
  sqlite-v2 engine (`2e898cf8`), which read the packages from its own SQLite store; `redesign/405` loads them as
  `npm:` packages. Its first start built a package cache (`.valuesets-2.db`) and took 853 s; the timed starts used
  that cache (9.1 s).

## Answers

Every timed answer of the task 56 driver was compared with the task 56 oracle (FHIRsmith built-in `d07b3133`). The
differing counts in the tables are the same for Rust new and Rust old in every row: the known differences of task 56
(EX01 page order with the FHIRsmith order off, EX02 `generalizes`, EX05, EX06 RxNorm pages, FS01 search totals). No
answer changed with the format. In the 50-client EX04 cells all 161,485 responses were checked against the
2026-11-18 oracle digests; none differed and none was an error.

## Where the time goes in the implicit SNOMED CT map

`perf record` on each server while it answered the CM01 request 20,000 times (`benchmarks/format1/profile_one.sh`):

- self time in `libsqlite3` is 33.9% of samples on the new server and 14.7% on the old; with 0.191 and 0.139 ms of
  server CPU per request that is about 0.065 ms against 0.020 ms of SQLite per request. The rest (routing, JSON,
  serialization) is about the same in both.
- The statements stepped for one request, logged with an `LD_PRELOAD` wrapper of `sqlite3_step` (`~/hobby/.agent-scratch/fhirsmith-next/task85/shim/`, not in the repository): new, one
  `SELECT id FROM concept WHERE cs_id=1 AND code=?` (`Edition::plain_id`, the refset's id) and the association
  query of `src/edition/associations.rs` over `record` (two steps); old, the association query over
  `refset_member` (two steps). No file system calls happen during the requests on either server (`strace`).
- Run outside the server with the server's pragmas (`query_only`, `mmap_size`, `locking_mode=EXCLUSIVE`) on the same
  files, the new association query takes 4.9 us and the old 6.0 us (Python `sqlite3`, the same SQLite 3.54.1).

So the extra 0.045 ms is spent inside SQLite but is not explained by the statements' own cost measured outside the
server. Not found: what makes the same statement about ten times dearer inside the server. Not fixed. Proposal:
time `association_codes` and `plain_id` inside the server (an `x-fhirsmith-timing` span on `$translate`, which has
none today) and compare a build with the refset id resolved once at open, as the catalog already does for its
relations. The regression is 0.05 ms on a 0.3 ms request; LK03 (+0.03 ms) and EX01 generated (+0.1 ms) were not
profiled.

## Tables

### Task 56 driver, both pools, three fresh starts per server

Median ms per request over the requests every server completed in all repeats, lowest-highest of three repeats;
"differs N" counts requests whose answer differs from the task 56 oracle. Generated by `benchmarks/task68/table.py`.


#### first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | Rust new (t1) | Rust old (v5) | js-sqlite-v2-t1 | t1 vs v5 | t1 vs js-sqlite-v2-t1 |
|---|---|---|---|---|---|---|---|
| LK01 | published | 100 | 0.48-0.49 | 0.41-0.56 | 0.67-1.03 | tie | faster 1.76x |
| LK02 | published | 100 | 0.46-0.49 | 0.45-0.47 | 0.73-0.75 | tie | faster 1.57x |
| LK03 | published | 100 | 0.23-0.26 | 0.20-0.22 | 0.36-0.38 | slower 1.17x | faster 1.52x |
| LK04 | published | 100 | 0.35-0.44 | 0.35-0.43 | 0.38-0.45 | tie | tie |
| LK05 | published | 100 | 0.18-0.22 | 0.20-0.22 | 0.32-0.40 | tie | faster 1.80x |
| VC01 | published | 100 | 0.25-0.38 | 0.30-0.34 | 0.43-0.56 | tie | faster 1.57x |
| VC02 | published | 100 | 0.35-0.41 | 0.33-0.38 | 0.42-0.46 | tie | faster 1.16x |
| VC03 | published | 100 | 0.29-0.40 | 0.37-0.41 | 0.53-0.57 | tie | faster 1.59x |
| SS01 | published | 100 | 0.19-0.23 | 0.20-0.24 | 0.33-0.40 | tie | faster 1.76x |
| CM01 | published | 98 | 0.30-0.35 | 0.24-0.28 | 0.64-0.68 | slower 1.25x | faster 2.04x |
| CM02 | published | 85 | 0.22-0.26 | 0.21-0.22 | 0.49-0.53 | tie | faster 2.13x |
| FS01 | published | 88 | 0.25-0.26 (differs 5) | 0.24-0.25 (differs 5) | 1.30-1.41 (differs 2) | tie | faster 5.34x (answer counts differ) |
| EX01 | published | 100 | 3.24-3.45 (differs 82) | 3.23-3.51 (differs 82) | 5.24-5.37 | tie | faster 1.59x (answer counts differ) |
| EX02 | published | 100 | 0.62-0.67 (differs 46) | 0.48-0.74 (differs 46) | 0.81-0.89 (differs 19) | tie | faster 1.32x (answer counts differ) |
| EX03 | published | 100 | 3.05-3.42 | 3.60-3.85 | 12.4-12.6 | faster 1.15x | faster 3.86x |
| EX04 | published | 34 | 17.8-22.5 | 20.1-21.4 | 295-309 | tie | faster 14.99x |
| EX05 | published | 99 | 0.75-0.90 (differs 8) | 0.76-0.84 (differs 8) | 0.81-0.87 (differs 2) | tie | tie (answer counts differ) |
| EX06 | published | 19 | 0.86-1.08 (differs 18) | 1.02-1.11 (differs 18) | 1.52-1.98 | tie | faster 1.81x (answer counts differ) |
| EX07 | published | 100 | 5.24-5.49 | 5.83-6.29 | 17.6-19.8 | faster 1.13x | faster 3.49x |
| EX08 | published | 100 | 1.55-1.70 | 1.98-2.28 | 7.46-7.58 | faster 1.31x | faster 4.63x |
| LK01 | generated | 100 | 0.35-0.49 | 0.39-0.52 | 0.51-0.56 | tie | faster 1.28x |
| LK02 | generated | 100 | 0.37-0.43 | 0.38-0.40 | 0.45-0.50 | tie | faster 1.19x |
| LK03 | generated | 100 | 0.22-0.25 | 0.22-0.23 | 0.30-0.38 | tie | faster 1.45x |
| LK04 | generated | 100 | 0.38-0.39 | 0.36-0.39 | 0.34-0.37 | tie | slower 1.08x |
| LK05 | generated | 100 | 0.22-0.23 | 0.21-0.22 | 0.30-0.33 | tie | faster 1.40x |
| VC01 | generated | 100 | 0.33-0.35 | 0.26-0.34 | 0.39-0.43 | tie | faster 1.21x |
| VC02 | generated | 100 | 0.31-0.37 | 0.34-0.36 | 0.45-0.48 | tie | faster 1.36x |
| VC03 | generated | 87 | 0.27-0.38 | 0.36-0.40 | 0.46-0.52 | tie | faster 1.52x |
| SS01 | generated | 100 | 0.22-0.25 | 0.20-0.22 | 0.30-0.39 | tie | faster 1.47x |
| CM01 | generated | 100 | 0.28-0.33 | 0.24-0.25 | 0.60-0.65 | slower 1.26x | faster 2.04x |
| CM02 | generated | 56 | 0.21-0.25 | 0.23-0.24 | 0.47-0.51 | tie | faster 2.10x |
| FS01 | generated | 100 | 0.30-0.34 (differs 13) | 0.27-0.31 (differs 13) | 1.25-1.52 (differs 5) | tie | faster 4.30x (answer counts differ) |
| EX01 | generated | 100 | 0.99-1.15 (differs 28) | 0.87-0.97 (differs 28) | 1.55-1.99 | slower 1.16x | faster 1.65x (answer counts differ) |
| EX02 | generated | 100 | 0.57-0.62 (differs 53) | 0.44-0.59 (differs 53) | 0.67-0.73 (differs 22) | tie | faster 1.18x (answer counts differ) |
| EX03 | generated | 100 | 0.81-0.95 | 1.30-1.34 | 1.73-1.89 | faster 1.51x | faster 2.06x |
| EX04 | generated | 100 | 1.11-1.19 | 1.08-1.26 | 2.77-2.93 | tie | faster 2.48x |
| EX05 | generated | 100 | 0.59-0.64 (differs 3) | 0.59-0.64 (differs 3) | 0.65-0.70 (differs 4) | tie | faster 1.09x (answer counts differ) |
| EX06 | generated | 100 | 0.98-1.15 (differs 20) | 0.91-1.11 (differs 20) | 0.59-0.63 | tie | slower 1.74x (answer counts differ) |
| EX07 | generated | 100 | 1.25-1.75 | 1.87-2.05 | 3.30-4.11 | faster 1.31x | faster 2.47x |
| EX08 | generated | 100 | 1.24-1.35 | 1.63-1.88 | 9.78-10.2 | faster 1.36x | faster 7.73x |

#### repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | Rust new (t1) | Rust old (v5) | js-sqlite-v2-t1 | t1 vs v5 | t1 vs js-sqlite-v2-t1 |
|---|---|---|---|---|---|---|---|
| LK01 | published | 100 | 0.46-0.51 | 0.48-0.57 | 0.60-0.62 | tie | faster 1.26x |
| LK02 | published | 100 | 0.61-0.63 | 0.58-0.66 | 0.63-0.64 | tie | tie |
| LK03 | published | 100 | 0.28-0.31 | 0.17-0.28 | 0.39-0.41 | slower 1.29x | faster 1.36x |
| LK04 | published | 100 | 0.33-0.43 | 0.36-0.44 | 0.38-0.38 | tie | tie |
| LK05 | published | 100 | 0.17-0.23 | 0.16-0.22 | 0.34-0.39 | tie | faster 1.83x |
| VC01 | published | 100 | 0.22-0.40 | 0.36-0.40 | 0.42-0.51 | tie | faster 1.50x |
| VC02 | published | 100 | 0.37-0.41 | 0.32-0.32 | 0.44-0.49 | slower 1.21x | faster 1.20x |
| VC03 | published | 100 | 0.32-0.42 | 0.36-0.43 | 0.54-0.55 | tie | faster 1.47x |
| SS01 | published | 100 | 0.23-0.23 | 0.19-0.28 | 0.33-0.39 | tie | faster 1.55x |
| CM01 | published | 98 | 0.33-0.37 | 0.27-0.34 | 0.62-0.66 | tie | faster 1.84x |
| CM02 | published | 85 | 0.24-0.30 | 0.21-0.30 | 0.45-0.51 | tie | faster 1.78x |
| FS01 | published | 88 | 0.29-0.32 (differs 5) | 0.30-0.31 (differs 5) | 1.21-1.29 (differs 2) | tie | faster 4.12x (answer counts differ) |
| EX01 | published | 100 | 2.96-3.37 (differs 82) | 3.17-3.42 (differs 82) | 4.39-4.51 | tie | faster 1.41x (answer counts differ) |
| EX02 | published | 100 | 0.69-0.72 (differs 46) | 0.58-0.71 (differs 46) | 0.77-0.81 (differs 19) | tie | faster 1.12x (answer counts differ) |
| EX03 | published | 100 | 2.62-3.17 | 3.49-3.83 | 11.7-11.7 | faster 1.27x | faster 4.04x |
| EX04 | published | 58 | 18.7-22.0 | 20.0-20.9 | 76.7-123 | tie | faster 4.90x |
| EX05 | published | 99 | 0.87-0.99 (differs 8) | 0.94-0.99 (differs 8) | 0.74-0.86 (differs 2) | tie | slower 1.16x (answer counts differ) |
| EX06 | published | 19 | 1.00-1.19 (differs 18) | 1.04-1.16 (differs 18) | 1.30-1.61 | tie | faster 1.33x (answer counts differ) |
| EX07 | published | 100 | 5.12-5.61 | 5.82-6.13 | 16.2-16.7 | faster 1.11x | faster 3.07x |
| EX08 | published | 100 | 2.00-2.12 | 2.48-2.74 | 2.35-3.39 | faster 1.27x | faster 1.39x |
| LK01 | generated | 100 | 0.38-0.56 | 0.38-0.56 | 0.46-0.54 | tie | tie |
| LK02 | generated | 100 | 0.42-0.46 | 0.38-0.43 | 0.43-0.48 | tie | tie |
| LK03 | generated | 100 | 0.25-0.28 | 0.23-0.25 | 0.32-0.38 | tie | faster 1.31x |
| LK04 | generated | 100 | 0.39-0.43 | 0.40-0.43 | 0.40-0.42 | tie | tie |
| LK05 | generated | 100 | 0.20-0.27 | 0.20-0.28 | 0.31-0.37 | tie | faster 1.44x |
| VC01 | generated | 100 | 0.35-0.35 | 0.31-0.39 | 0.41-0.47 | tie | faster 1.26x |
| VC02 | generated | 100 | 0.40-0.42 | 0.33-0.39 | 0.46-0.46 | slower 1.13x | faster 1.13x |
| VC03 | generated | 87 | 0.36-0.41 | 0.38-0.43 | 0.53-0.53 | tie | faster 1.37x |
| SS01 | generated | 100 | 0.22-0.26 | 0.22-0.29 | 0.38-0.39 | tie | faster 1.61x |
| CM01 | generated | 100 | 0.32-0.37 | 0.24-0.26 | 0.62-0.63 | slower 1.40x | faster 1.81x |
| CM02 | generated | 56 | 0.19-0.29 | 0.24-0.25 | 0.49-0.49 | tie | faster 2.01x |
| FS01 | generated | 100 | 0.31-0.33 (differs 13) | 0.25-0.33 (differs 13) | 1.21-1.87 (differs 5) | tie | faster 4.79x (answer counts differ) |
| EX01 | generated | 100 | 1.10-1.12 (differs 28) | 0.98-1.06 (differs 28) | 1.47-1.53 | slower 1.08x | faster 1.35x (answer counts differ) |
| EX02 | generated | 100 | 0.55-0.57 (differs 53) | 0.59-0.60 (differs 53) | 0.69-0.77 (differs 22) | faster 1.05x | faster 1.30x (answer counts differ) |
| EX03 | generated | 100 | 0.85-1.01 | 1.34-1.38 | 1.53-1.74 | faster 1.45x | faster 1.75x |
| EX04 | generated | 100 | 1.11-1.17 | 1.21-1.23 | 2.72-2.85 | faster 1.07x | faster 2.45x |
| EX05 | generated | 100 | 0.60-0.61 (differs 3) | 0.58-0.61 (differs 3) | 0.63-0.64 (differs 4) | tie | faster 1.04x (answer counts differ) |
| EX06 | generated | 100 | 0.96-1.12 (differs 20) | 1.00-1.11 (differs 20) | 0.55-0.61 | tie | slower 1.79x (answer counts differ) |
| EX07 | generated | 100 | 1.31-1.46 | 1.88-1.97 | 2.65-2.83 | faster 1.39x | faster 1.97x |
| EX08 | generated | 100 | 1.29-1.63 | 1.85-1.92 | 9.64-9.79 | faster 1.29x | faster 6.64x |

#### first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | Rust new (t1) | Rust old (v5) | js-sqlite-v2-t1 | t1 vs v5 | t1 vs js-sqlite-v2-t1 |
|---|---|---|---|---|---|---|---|
| LK01 | published | 100 | 1.01-1.23 | 1.12-1.23 | 3.49-3.78 | tie | faster 3.24x |
| LK02 | published | 100 | 1.42-1.57 | 1.48-1.61 | 3.75-3.88 | tie | faster 2.55x |
| LK03 | published | 100 | 0.73-0.93 | 0.82-0.89 | 1.77-1.92 | tie | faster 2.23x |
| LK04 | published | 100 | 1.03-1.07 | 0.99-1.05 | 2.11-2.27 | tie | faster 2.08x |
| LK05 | published | 100 | 0.61-0.79 | 0.34-0.60 | 1.78-1.80 | slower 1.49x | faster 2.56x |
| VC01 | published | 100 | 0.81-0.89 | 0.84-0.89 | 2.51-2.63 | tie | faster 3.02x |
| VC02 | published | 100 | 0.83-0.88 | 0.95-0.98 | 2.56-3.48 | faster 1.13x | faster 3.53x |
| VC03 | published | 99 | 0.92-0.97 | 0.90-0.93 | 3.01-3.08 | tie | faster 3.23x |
| SS01 | published | 100 | 0.68-0.73 | 0.43-0.76 | 1.62-1.68 | tie | faster 2.34x |
| CM01 | published | 96 | 0.84-1.05 | 0.63-0.82 | 3.95-4.21 | slower 1.31x | faster 4.31x |
| CM02 | published | 85 | 0.69-0.92 | 0.72-0.85 | 2.59-2.72 | tie | faster 3.29x |
| FS01 | published | 92 | 1.01-1.15 (differs 7) | 0.88-1.19 (differs 7) | 7.63-8.28 (differs 1) | tie | faster 7.37x (answer counts differ) |
| EX01 | published | 100 | 7.60-8.56 (differs 87) | 7.11-9.27 (differs 87) | 40.0-40.6 | tie | faster 4.99x (answer counts differ) |
| EX02 | published | 99 | 1.60-1.83 (differs 49) | 1.65-1.78 (differs 49) | 4.99-5.31 (differs 13) | tie | faster 3.00x (answer counts differ) |
| EX03 | published | 100 | 5.86-5.93 | 6.52-7.45 | 117-123 | faster 1.18x | faster 20.42x |
| EX04 | published | 34 | 49.2-54.9 | 46.4-51.8 | 2666-3076 | tie | faster 55.16x |
| EX05 | published | 100 | 2.18-2.30 (differs 4) | 2.36-2.53 (differs 4) | 5.37-5.49 | faster 1.09x | faster 2.43x (answer counts differ) |
| EX06 | published | 19 | 4.45-6.12 (differs 18) | 3.82-5.66 (differs 18) | 6.44-9.34 | tie | faster 1.49x (answer counts differ) |
| EX07 | published | 100 | 10.6-11.1 | 12.5-13.1 | 176-191 | faster 1.18x | faster 16.94x |
| EX08 | published | 100 | 3.11-4.26 | 4.62-5.07 | 156-164 | faster 1.32x | faster 43.37x |
| LK01 | generated | 100 | 1.19-1.27 | 1.11-1.48 | 2.65-2.77 | tie | faster 2.20x |
| LK02 | generated | 100 | 1.17-1.20 | 1.14-1.21 | 2.69-2.87 | tie | faster 2.34x |
| LK03 | generated | 100 | 0.78-0.87 | 0.68-0.83 | 1.52-1.67 | tie | faster 1.93x |
| LK04 | generated | 100 | 0.93-1.00 | 0.91-1.02 | 1.82-1.92 | tie | faster 1.94x |
| LK05 | generated | 100 | 0.71-0.75 | 0.69-0.78 | 1.58-1.66 | tie | faster 2.23x |
| VC01 | generated | 100 | 0.84-0.93 | 0.78-0.89 | 2.27-2.31 | tie | faster 2.59x |
| VC02 | generated | 100 | 0.63-0.87 | 0.82-0.85 | 2.20-2.30 | tie | faster 3.00x |
| VC03 | generated | 73 | 0.79-1.05 | 0.92-0.93 | 2.86-2.92 | tie | faster 3.15x |
| SS01 | generated | 100 | 0.63-0.73 | 0.65-0.79 | 1.54-1.57 | tie | faster 2.29x |
| CM01 | generated | 100 | 0.84-0.90 | 0.81-0.88 | 3.53-3.58 | tie | faster 4.08x |
| CM02 | generated | 56 | 0.63-0.78 | 0.72-0.82 | 2.83-2.89 | tie | faster 4.06x |
| FS01 | generated | 100 | 1.11-1.18 (differs 5) | 0.96-1.06 (differs 5) | 5.87-6.15 (differs 1) | slower 1.13x | faster 5.26x (answer counts differ) |
| EX01 | generated | 100 | 4.82-5.36 (differs 33) | 3.64-5.39 (differs 33) | 22.7-24.2 | tie | faster 4.61x (answer counts differ) |
| EX02 | generated | 100 | 1.68-1.87 (differs 39) | 1.66-1.69 (differs 39) | 4.51-6.24 (differs 20) | tie | faster 3.03x (answer counts differ) |
| EX03 | generated | 100 | 2.58-2.71 | 3.09-3.61 | 35.5-36.0 | faster 1.27x | faster 13.53x |
| EX04 | generated | 97 | 2.50-3.25 | 2.59-2.97 | 101-102 | tie | faster 35.33x |
| EX05 | generated | 100 | 1.42-1.63 (differs 5) | 1.40-1.51 (differs 5) | 3.91-4.06 (differs 3) | tie | faster 2.61x (answer counts differ) |
| EX06 | generated | 100 | 4.05-4.74 (differs 23) | 3.93-4.55 (differs 23) | 3.36-3.62 | tie | slower 1.26x (answer counts differ) |
| EX07 | generated | 100 | 10.0-11.3 | 10.2-13.5 | 165-173 | tie | faster 15.85x |
| EX08 | generated | 100 | 3.19-4.16 | 4.23-4.62 | 109-128 | faster 1.20x | faster 32.23x |

#### starts

| server | startup s | resident MiB at start (anonymous / file) | peak MiB |
|---|---|---|---|
| Rust new (t1) | 10.99-12.36 | 2063-2064 (2051-2052 / 11) | 4589-4727 |
<!-- load before: ['2.61', '2.56', '2.17'] -->
| Rust old (v5) | 10.82-12.23 | 2064-2065 (2053 / 11) | 4842-4950 |
<!-- load before: ['2.15', '2.26', '1.91'] -->
| js-sqlite-v2-t1 | 9.1 | 2225-2736 (2133-2645 / 91) | 3826-4161 |
<!-- load before: ['1.93', '2.21', '2.21'] -->

### Small requests one at a time (task 68 section 1)

`benchmarks/task68/probe.py`, 3,000 requests a round, lowest-highest of three round medians, server CPU from
`/proc/<pid>/stat`. Two starts of each binary.

| request | new: client ms | new: server CPU ms | new, status binary: server CPU ms | old: client ms | old: server CPU ms | old, second start: server CPU ms |
|---|---|---|---|---|---|---|
| unknown-route | 0.103-0.103 | 0.027 | 0.029 | 0.102-0.103 | 0.024 | 0.026 |
| metadata | 0.270-0.276 | 0.144 | 0.144 | 0.254-0.280 | 0.146 | 0.141 |
| vc-unknown-system | 0.183-0.216 | 0.094 | 0.097 | 0.168-0.193 | 0.088 | 0.097 |
| LK03 small lookup | 0.208-0.248 | 0.111 | 0.108 | 0.225-0.254 | 0.114 | 0.113 |
| LK01 snomed lookup | 0.454-0.487 | 0.328 | 0.336 | 0.465-0.510 | 0.341 | 0.342 |
| LK02 loinc lookup | 0.444-0.461 | 0.343 | 0.386 | 0.428-0.493 | 0.350 | 0.361 |
| LK02g loinc part lookup | 0.336-0.349 | 0.201 | 0.216 | 0.329-0.336 | 0.198 | 0.197 |
| LK04 rxnorm lookup | 0.425-0.447 | 0.291 | 0.287 | 0.423-0.439 | 0.287 | 0.280 |
| VC01 snomed validate | 0.327-0.338 | 0.201 | 0.212 | 0.313-0.355 | 0.197 | 0.200 |
| VC02 validate+display | 0.309-0.350 | 0.201 | 0.214 | 0.333-0.359 | 0.204 | 0.203 |
| VC03 validate is-a | 0.365-0.400 | 0.248 | 0.240 | 0.377-0.386 | 0.238 | 0.220 |
| SS01 subsumes | 0.215-0.235 | 0.109 | 0.108 | 0.194-0.234 | 0.106 | 0.102 |
| CM01 implicit map | 0.303-0.336 | 0.191 | 0.198 | 0.267-0.271 | 0.139 | 0.140 |
| CM02 map | 0.236-0.274 | 0.131 | 0.134 | 0.263-0.286 | 0.136 | 0.140 |

### EX04 at 50 clients

`benchmarks/format1/ex04_k6.py`: the upstream k6 case wrapped by `tools/measure/checked.js`, warm-up 3 s at 10 clients,
then 15 s at 50, three fresh starts per server, order alternated. Generated by `benchmarks/format1/ex04_table.py`.

| pool | server | p95 ms, lowest-highest of 3 | median ms | requests timed per 15 s cell | answers checked / differing |
|---|---|---|---|---|---|
| published | Rust new, t1 files | 452.7-487.8 | 335.5-373.3 | 2011-2217 | 6338 / 0 |
| published | Rust old, v5 files | 433.3-465.3 | 328.3-354.2 | 2101-2293 | 6591 / 0 |
| nonrepeating | Rust new, t1 files | 52.5-55.0 | 24.7-26.9 | 24247-26333 | 75389 / 0 |
| nonrepeating | Rust old, v5 files | 52.5-57.0 | 25.9-27.1 | 23647-25076 | 73167 / 0 |

## Commands

    S=~/hobby/.agent-scratch/fhirsmith-next
    flock $S/heavy.lock benchmarks/format1/run.sh $S/task85/perf $S/format1/bin/v5-main-edefc1a \
        $S/runs/target-85/release/fhirsmith-next
    python3 benchmarks/task68/table.py $S/task85/perf/results t1
    python3 benchmarks/format1/ex04_table.py $S/task85/perf/ex04
    # CM01 profile (per server):
    CM='/ConceptMap/$translate?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_cm%3D900000000000526001&system=http%3A%2F%2Fsnomed.info%2Fsct&code=170395004&target=http%3A%2F%2Fsnomed.info%2Fsct'
    flock $S/heavy.lock benchmarks/format1/profile_one.sh $S/task85/perf cm01-t1 \
        $S/runs/target-85/release/fhirsmith-next $S/task85/perf/manifest-shared-t1.json "$CM" 20000

`run.sh` writes the manifests and the JS data directory (`benchmarks/format1/setup.sh`), runs the driver
(`benchmarks/task68/matrix.py` with the servers `rust:t1:<binary>:manifest=<t1 manifest>`, `rust:v5:<binary>`,
`js-sqlite-v2-t1`), the probes (`benchmarks/format1/probe_rust.sh`) and the 50-client EX04 cells. The k6 binary the
earlier tools name (`runs/healthsamurai/k6-v1.6.1-linux-amd64/k6`) was deleted in a disk cleanup; k6 v1.6.1 was
downloaded again (release checksum checked) and is passed as `K6`. The EX04 manifests drop the UK 20230412 edition
of the 2026-11-18 manifest (its v5 file was deleted; EX04 does not use it). Raw records:
`~/hobby/.agent-scratch/fhirsmith-next/task85/perf/` (`results/`, `probe-*.txt`, `ex04/`, `perf-*.txt`).

## Not measured

- No TermBox and no FHIRsmith built-in server in this session; their task 56 columns are not repeated.
- No held-out pool, no answer-reuse-on pass.
- Start memory by manifest subset (task 68 `memsub.py`) was not repeated; only the start of the shared catalog.
- The full replay manifest (31 editions) was not timed; only the three-edition shared catalog.
