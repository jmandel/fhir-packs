# Fixed per-request cost: allocator, SQLite memory count, readers (task 172)

Measured 2026-11-30 on the 6-core development box, loopback only, `FHIRSMITH_ANSWER_REUSE=off` on every Rust server.
Before = main `baadd68` (`task172/server-base`), after = branch `task172-alloc-readers` (`server-final`, `c08f8cd`).
Both built `--release` with line-table debug info (code generation as the plain release build). The box was shared
with other agents (a long-running process outside the lock and builds between batches): throughput moves by 5-10%
between repeats, so every comparison below is of binaries run in turn in the same hold of the heavy lock, three
rounds each, with the median and range given. Scripts, runs and profiles: `../.agent-scratch/fhirsmith-next/task172/` (`scripts/load.sh`, `ab.sh`, `abtab.py`
for throughput; `trio.sh`, `runA.sh`, `sumA.py`, `pair.py`, `slow.sh` for single requests; `mm.sh` for memory;
`flat.py`, `split.py`, `incl.py`, `under.py`, `hashcallers.py` for the profiles).

## What changed

1. **jemalloc is the global allocator** (`tikv-jemallocator`, `src/main.rs`): Rust's allocations go to jemalloc's
   per-thread caches; its unused pages go back to the system after 1 s (default 10 s) from a background thread, so
   an idle server returns them too. SQLite (the system `libsqlite3`) keeps glibc's malloc.
2. **SQLite does not count its memory** (`sqlite3_config(SQLITE_CONFIG_MEMSTATUS, 0)` before any connection): the
   count is updated under one process-wide mutex on every SQLite allocation and nothing reads it.

Answers: every timed request's body is the same before and after but for the listening port and a random session id
(below). `cargo test --release --locked --all-targets
-- --include-ignored` with the `editions-t1/fixtures` directory: 638 passed, 0 failed; clippy `-D warnings` and fmt
clean.

## Throughput: 4 CPUs, 16 GiB (task 171's `up.sh`), 10 s per cell, three rounds alternating

Requests per second answered 200, median of three rounds (range):

| mix, connections | before | after | per core used, before -> after |
|---|---|---|---|
| cheap, 1 | 2,113 (2,071-2,154) | 2,380 (2,364-2,433) | 2,672 -> 3,086 |
| cheap, 64 | 15,201 (13,902-15,470) | 21,076 (20,096-21,227) | 4,061 -> 5,573 |
| expand, 1 | 326 (298-328) | 390 (383-404) | 323 -> 394 |
| expand, 64 | 1,321 (1,050-1,401) | 1,804 (1,803-1,818) | 342 -> 461 |
| replay, 1 | 600 (555-627) | 850 (807-918) | 486 -> 855 |
| replay, 64 | 3,188 (2,736-3,196) | 4,542 (4,225-4,544) | 835 -> 1,176 |

In plain terms: **cheap calls on 4 CPUs at 64 connections, 15,200 -> 21,100 a second** (39% more; about 5,600 per
core against single-threaded Node's ~2,900). One connection sending cheap calls one after another: 0.47 -> 0.42 ms a
call. (Task 171 measured 13,600/s with answer reuse on and a different build; these runs have reuse off.)

Memory of the same runs (the scope's): after the load 616 -> 378 MiB, after 60 s idle 614 -> 298 MiB (anonymous
596 -> 277).

Task 157's plateau (`task157/bin/mem.py` as its `mm.sh`: 16 distinct 17 MB uploads, 4 whole-system validations of
5.6 MB uploads, 4 CodeableConcepts of 1,000 codings), RSS / anonymous MB: highest 1,267 / 881 before, 995 / 660
after; after 10 s and 60 s idle 1,232 / 817 before (nothing returned), 635 / 222 after (returned within 3 s).

## Single requests (per-call minimum, ms)

Part A of task 163 (`runA.sh`: task 148's 413 requests and task 149's 406), before against after on the two Rust
servers of `trio.sh` (`SIDECAR=off NOJS=1`), 5 rounds (3 for calls over 1 s), run `final`:

- Bodies: 816 of 819 equal; the other 3 are the two metadata answers, which name the server's port, and a session
  start, which names its random cache id.
- Sum of the minima 25,630 -> 23,351 ms; median request 0.92 of before; 206 faster and 15 slower by more than 10%
  and 0.2 ms.
- The 123 lookups, validations and subsumption tests under 2 ms: median 0.33 -> 0.31 ms. Examples: LOINC `$lookup`
  (`lk-loinc`) 0.60 -> 0.54 ms, SNOMED CT `$lookup` with every property (`lk-sct-props-all`) 0.80 -> 0.66 ms, the
  SNOMED CT root `$lookup` 1.23 -> 1.04 ms, a Chinese LOINC display (`lk-loinc-zh`) 0.94 -> 0.79 ms.
- Large ones: `patho/rep-tx-resource-100000` 1,555 -> 1,203 ms, `icd11-mms-c10000` 1,024 -> 818, a 500,000-concept
  upload validated again (`cs500000-vc-repeat`) 656 -> 541, `cc-mixed-5000` 803 -> 685.
- The 15 slower ones, sent again in two pairs with the servers' places swapped (`slow.sh`): 12 were noise (level or
  faster in at least one order, e.g. `imp-wide-intersect-50` 138 -> 155 in part A, 156 -> 126 and 147 -> 133 again;
  `upload/sess-start-100k`, one round only, 113 -> 133 then 197 -> 151 and 187 -> 160). Three stayed 5-10% slower in
  both orders: `sct-isa-and-inactive` 4.02 -> 4.25 and 3.98 -> 4.38 ms, `patho/long-loinc-code-1000000` 4.76 -> 5.26
  and 5.11 -> 5.54, `search/cs-content` 62.9 -> 64.8 and 62.6 -> 71.6.

## Where the time went: profile of the 64-connection cheap flood

`perf record -F 999 --call-graph dwarf` for 8 s of the cheap mix at 64 connections, before (14,500/s while profiled;
33,379 samples, all on the server's threads). By library: server code 40.7%, glibc 33.1%, SQLite 21.6%, kernel 3.0%.

glibc split (this glibc is stripped: the unnamed addresses are attributed by their place in `libc.so.6`, all of them
between `timer_settime` and `reallocarray`, that is `malloc.c`'s internals):

| | share of all samples |
|---|---|
| malloc, free, realloc and their internals (`_int_malloc`, `_int_free`, arena locks `__lll_lock_wait/wake_private`) | 26.1% |
| memcpy / memmove / memset / memcmp | 5.8% |
| pthread mutex (SQLite's mutexes) and futex | 0.8% (and about 1-2.5% in the kernel under them) |
| I/O syscalls and other | 0.5% |

Top 25 symbols before:

| % | library | symbol |
|---|---|---|
| 6.77 | SQLite | sqlite3VdbeExec |
| 3.12 | glibc | malloc |
| 3.03 | glibc | free |
| 1.81 | server | serde_json format_escaped_str |
| 1.68 | server | IndexMap<String, Value>::get_mut (serde_json `Map`) |
| 1.62 | glibc | malloc.c internal (0xa62e8) |
| 1.43 | server | IndexMap push_entry |
| 1.39 | server | SipHash write |
| 1.38 | server | RandomState::hash_one<&String> |
| 1.36 | SQLite | sqlite3BtreeIndexMoveto |
| 1.28 | glibc | malloc.c internal (0xa4efb) |
| 1.28 | SQLite | sqlite3BtreeTableMoveto |
| 1.22 | server | serde_json Value::serialize |
| 1.18 | server | IndexMap insert_full |
| 1.17 | server | Edition::read_facts_with |
| 1.15 | glibc | malloc.c internal (0xa62ff) |
| 1.11 | server | RandomState::hash_one<&str> |
| 1.05 | SQLite | btreeInitPage |
| 1.01 | glibc | malloc.c internal (0xa79b9) |
| 0.87 | server | core::str::from_utf8 |
| 0.84 | server | SipHash write |
| 0.83 | glibc | malloc.c internal (0xa799d) |
| 0.78 | glibc | malloc.c internal (0xa6e4b) |
| 0.70 | glibc | pthread_mutex_lock (callers: SQLite) |
| 0.69 | server | engine::wire::part<Value> |

After (`server-je-ms`, the final code; 20,700/s while profiled): server code 61.9% (jemalloc's functions included,
about 9%), SQLite 26.0%, glibc 9.0% (memcpy and the like 6.8%, malloc/free 1.1% — SQLite's — mutex 0.9%), kernel 1.3%.
What remains is building and serialising `serde_json::Value` trees (IndexMap inserts and lookups, SipHash of their
keys, String clones; task 174) and SQLite's own work.

A frame-pointer build of the same code (`server-base-fp`, `--call-graph fp`) gives inclusive shares: the worker
threads 85.7% (the engine 72.4%, of which `read_facts_with` 35.7% and SQLite 22%; serialising and freeing the answer
in `http::run` 8.9%), the HTTP threads (hyper, tokio, socket I/O) 12-14%.

## Tried and dropped, with numbers

**Allocators** (same session, three rounds each; median requests per second, cheap / expand / replay at 64
connections; then memory):

| allocator | cheap c1 | cheap c64 | expand c64 | replay c64 | after task 157's upload plateau, then 60 s idle (RSS / anon MB) |
|---|---|---|---|---|---|
| glibc | 2,200 | 14,602 | 1,321 | 2,911 | 1,232 / 817 |
| mimalloc (Rust only) | 2,520 | 20,154 | 1,819 | 3,983 | 704 / 289 |
| mimalloc, also SQLite's malloc (`override`) | 2,477 | 20,702 | 1,827 | 3,848 | 764 / 351 |
| jemalloc, 1 s decay, background thread (chosen) | 2,417 | 19,944 | 1,843 | 4,483 | 646 / 232 (already at 3 s) |
| jemalloc as above, also SQLite's malloc (unprefixed) | 2,396 | 17,174 | 1,838 | 4,543 | 643 / 230 |
| jemalloc, 1 s decay, no background thread | 2,350 | 18,594 | 1,640 | 4,442 | 772 / 358 (idle pages not returned) |

Per-call minima on 211 requests (task 149's `all-small`, `upload-a`, `batch`), glibc against each, in pairs:
mimalloc median 0.89 of glibc, none slower; mimalloc override 0.89, two slower (`upload/cs500000-vc-repeat`
616 -> 849 ms, `vc/cc-mixed-5000` 679 -> 847); jemalloc with background thread 0.90, none slower (sum of minima
5,667 -> 4,866 ms); jemalloc without it 0.92, four slower (`upload/cs300000-vc-first` 352 -> 401, as task 157 saw).
jemalloc with the background thread and mimalloc are level on cheap calls; jemalloc is chosen for the replay mix
(+12% over mimalloc) and for returning upload memory within seconds. Routing SQLite's malloc to either allocator
gained nothing (and cost 14% of cheap throughput with jemalloc), so SQLite keeps glibc's.

**SQLite memory count off**: cheap at 64 connections 18,670 (18,502-19,930) -> 20,328 (20,290-21,199), +9%, the
other cells level; kept because it is one call with nothing to lose.

**Worker-local edition readers (item 3): not done.** `Readers::take`, the `ReaderLease` drop, the `PathBuf`-keyed
maps (`Readers::idle`, `View::connections`) and their hashing together are 0.15-0.3% of the cheap flood's samples,
before and after the allocator change; Rust mutex contention (`futex::Mutex::lock_contended`) 0.02-0.05%. Removing
them could not move throughput measurably.

**Fast hashers (item 4): not done.** SipHash is 5-7% of the flood. By the map that hashed (frame-pointer profile):
`serde_json::Map` (an `IndexMap` with `RandomState`, no hasher choice in serde_json) about 4%; std `HashMap<String,
_>` 1.2%, nearly all in `edition/facts.rs` (`read_facts_with`, `facts::push`: per-request maps keyed by property and
field names from the edition); `TypeId` maps in hyper/axum 0.2%; `(u32, ...)` keys 0.15%; `PathBuf` 0.1%. The part
outside serde_json that a mechanical change could reach is about 1.4% of CPU, in a file task 174 is rewriting, so it
was left. No map keyed by request-body strings was changed.

**Other fixed costs (item 5): nothing worth removing.** `prepare_cached` (statement lookup by SQL text, rusqlite's
ahash LRU) 0.6-0.9%; `View::with_params` and building the `View` 0.2-0.3%, dropping it 0.5%; the HTTP threads'
part is hyper's parsing and writing and socket syscalls, none above 1%. Starting the response buffer larger than
serde_json's 128 bytes would save its few `realloc`s (under 1%); not measured, not done.

## Verified and inferred

- Verified: bodies equal on every timed request; tests, clippy, fmt; throughput and memory as tabled (same session,
  alternating); the jemalloc options in effect (`_RJEM_MALLOC_CONF=stats_print:true` prints `background_thread:
  true`, `dirty_decay_ms: 1000`).
- Inferred: the glibc split relies on the address ranges of this stripped `libc.so.6` (malloc.c between
  `timer_settime` and `reallocarray`, string functions above 0x150000); the dwarf call graphs lost the caller for
  about 40% of samples, so caller attributions come from the frame-pointer build of the same code.
