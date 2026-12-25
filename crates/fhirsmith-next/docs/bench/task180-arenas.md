# Page faults after a pause: pool thread order and jemalloc's page return (task 180)

Branch `task180-arenas` on main `f3423e3`: two code commits (`src/http/pool.rs`, `src/http.rs`, `src/main.rs`; the
second adds a test) and this report.

## Result

A request after a short pause (1.5 s or 10 s) no longer faults its memory in again, for all nine requests task 179
listed, apart from SQLite's own faults in `long-code-10000000` (glibc, back to back as well). Two changes, both
needed:

1. **The request pool wakes the thread that became free last** (it woke the one that had waited longest, so
   requests that came one at a time went round every pool thread in turn).
2. **jemalloc does not hand offered pages back by itself** (`muzzy_decay_ms:-1`, was `60000`); a thread of the
   server hands every unused page back after 60 s without a request (`return_memory_when_idle`, `main.rs`).

Cost: memory. Under load the server keeps the pages it freed (as pages the kernel may take, `MADV_FREE`) until
it has been idle for a minute: the 4-CPU scope held 1.2-1.3 GiB at the end of the expansion and replay floods
against 0.4-0.6 GiB on main, and 1.9-2.0 GiB against 0.4 GiB at the end of the Health Samurai tests (peak 2.0
against 1.3 GiB). After 70 s idle both are at the same level (310 / 323 MiB, 388-391 / 392-393 MiB).
Throughput: higher with 1-4 connections (expansions at one connection 351 -> 504/s), within 4% either way from 16
connections up.

## What faults after a pause, measured

Per-thread minor faults and CPU time from `/proc/<pid>/task/*/stat` and `schedstat` around each send
(`benchmarks/task180/scripts/probe.py`): one warm-up send, 1.5 s idle, a timed send, 10 s idle, a timed send,
then five sends back to back. Rust server alone per CPU pair in `trio.sh` (`NOJS`, answer reuse off), three
pool threads (`tx-worker-0..2`, two CPUs + 1).

- **Each send went to the next pool thread.** On main the warm-up ran on `tx-worker-1`, the send after 1.5 s on
  `tx-worker-2`, the send after 10 s on `tx-worker-0`, in each of the 18 request/server pairs of the first
  session. The pool's threads waited on one condition variable, and the kernel wakes the longest waiter first.
  So a request after a pause landed on a thread whose jemalloc arena had last held that memory two or three
  requests earlier. This is task 179's explanation, now verified: the faults are counted on the `tx-worker`
  thread that ran the request (on the `tokio-rt-worker` threads for the 20 MB whitespace bodies, which are read
  there).
- **jemalloc handed pages back within about a second of offering them.** `strace` of the server (seccomp
  filter, `madvise` only) shows the background thread calling `MADV_FREE` on a range and `MADV_DONTNEED` on the
  same range a fraction of a millisecond later (294 MiB of `MADV_DONTNEED` from that thread in an 18 s session,
  start-up included). In jemalloc
  5.3 (`pac.c` / `arena.c`), the background thread purges with "always" eagerness: any pages above the decay
  curve's limit go at once, and pages that moved to the muzzy state since the muzzy curve's last epoch (60 s
  / 200 = 300 ms) are not yet in its backlog, so they are above the limit. `muzzy_decay_ms:60000` therefore
  kept almost nothing; equal dirty and muzzy times (5 s / 5 s, 10 s / 10 s) behave the same way (below).
  `MADV_FREE` itself costs nothing on reuse: a 40 MiB region written, freed with `MADV_FREE`, left 1.5 s and
  written again took 0 faults (10,240 with `MADV_DONTNEED`).
- **Back to back** every request is fault-free on both binaries except `long-code-10000000`, which faults
  600-8,600 pages a send in SQLite (glibc, not jemalloc): `perf record -e page-faults` puts 74% of them under
  `sqlite3_step` (copying the 10 MB string into a temporary B-tree and reading it back, `setResultStrOrError`)
  and almost all the rest in glibc's `memcpy` without a usable stack.

Which change removes which faults (one session each, 1.5 s idle / 10 s idle / back to back, ms with faults in
brackets; same session for each pair):

| request | main | pool order only | `muzzy:-1` only | both (branch) |
|---|---|---|---|---|
| `imp-wide-intersect-50` | 160.6 (25,646) / 152.3 (21,324) / 121.7 | 144.1 (17,770) / 142.6 (14,536) / 111.2 | 143.3 (19,289) / 156.2 (25,101) / 112.7 | 116.9 (1,068) / 115.0 (39) / 109.5 |
| `long-code-10000000` | 200.3 (40,809) / 177.7 (29,351) / 140.9 | 208.5 (45,915) / 203.2 (44,007) / 138.9 | 180.7 (32,640) / 175.3 (26,728) / 142.0 | 129.7 (3,202) / 123.8 (1,180) / 122.6 |
| `long-display-10000000` | 113.8 (29,291) / 87.7 (12,650) / 60.6 | 68.5 (1,021) / 90.6 (15,800) / 62.3 | 65.8 (1) / 72.1 (4,892) / 60.6 | 66.8 (107) / 63.2 (0) / 60.9 |
| `long-regex-1000000` | 124.6 (21,737) / 95.7 (3,970) / 82.0 | 105.0 (10,534) / 105.9 (11,238) / 78.4 | 89.2 (1,008) / 90.9 (1,706) / 81.8 | 86.7 (2) / 86.0 (129) / 79.4 |
| `cs-name-contains` | 78.2 (8,427) / 75.4 (7,467) / 69.1 | 79.5 (8,889) / 85.3 (13,240) / 62.3 | 63.4 (4) / 66.2 (1,107) / 61.0 | 63.8 (0) / 61.6 (0) / 60.5 |

The pool order alone does not help much: the thread keeps its arena, but jemalloc has handed the pages back
anyway. `muzzy:-1` alone helps when the pause lands on a thread whose arena still holds the pages and not
otherwise (`imp-wide-intersect-50`). Both together leave 0-1,100 faults.

## The nine requests

Single requests, three samples per binary (one session main vs branch, a second with two rounds, servers
swapped), median of the three; ms, faults in brackets:

| request | main: 1.5 s idle | main: 10 s idle | main: back to back | branch: 1.5 s idle | branch: 10 s idle | branch: back to back |
|---|---|---|---|---|---|---|
| `148/imp-wide-intersect-50` | 151.6 (22,209) | 153.2 (23,323) | 121.5 | 116.9 (559) | 115.3 (0) | 110.1 |
| `148/sct-module-intl` | 8.2 (1,603) | 7.6 (1,076) | 5.2 | 6.1 (0) | 6.4 (0) | 4.8 |
| `149/patho/long-code-10000000` | 191.5 (39,866) | 177.7 (33,847) | 147.2 | 138.8 (7,790) | 137.9 (6,844) | 132.6 |
| `149/patho/long-display-10000000` | 107.3 (25,603) | 89.1 (14,220) | 61.0 | 67.6 (107) | 65.2 (0) | 61.2 |
| `149/patho/long-regex-1000000` | 119.4 (19,664) | 131.4 (27,196) | 82.4 | 86.7 (0) | 86.5 (0) | 80.1 |
| `149/search/cs-name-contains` | 77.3 (8,131) | 85.7 (13,496) | 69.1 | 63.8 (0) | 62.3 (0) | 60.5 |
| `149/patho/ws-inner-20m` | 35.3 (195) | 44.1 (4,884) | 33.1 | 35.7 (28) | 37.0 (0) | 34.2 |
| `149/patho/ws-lead-20000000` | 47.2 (7,450) | 37.4 (149) | 34.5 | 35.9 (0) | 35.5 (0) | 34.3 |
| `149/patho/long-code-1000000` | 13.4 (2,984) | 13.7 (2,025) | 8.2 | 8.6 (0) | 9.5 (0) | 8.2 |

So `sct-module-intl` takes 6.1-6.4 ms after a 1.5 s or 10 s pause on the branch, 7.6-8.2 ms on main (up to 10.9
ms in single samples), 4.8-5.2 ms back to back on both. The remaining faults of `long-code-10000000` are
SQLite's (above). After more than 60 s idle the branch hands its memory back and pays the faults again, as main
does: `sct-module-intl` 12.2 ms (3,677 faults) after 70 s idle, main 6.4 ms in the same session;
`long-display-10000000` 124.5 / 122.1 ms, `cs-name-contains` 92.9 / 92.5 ms.

Bodies were byte-equal between main and the branch for every send above (sha256 after masking `id`,
timestamps, uuids and the server's port).

## The 819 requests

`FHIRSMITH_ANSWER_REUSE=off RS0=<branch binary> NORS1=1 scripts/runA.sh c180`, tabulated by
`benchmarks/task179/scripts/tab179.py c180 c179 c170` (all 819 answered on both servers, no deadline):

| | before the round (`c170`) | main (`c179`) | branch (`c180`) |
|---|---|---|---|
| requests faster than cold JS (of 819) | 789 | 800 | 804 |
| median Rust time / JS time | 0.36 | 0.33 | 0.33 |
| sum of the 819 minimums, Rust / JS | 26.4 s / 329 s | 20.8 s / 323 s | 19.0 s / 324 s |
| slower than JS by >10% and >= 1 ms | 26 | 9 | 7 |
| slower than `c170` by >10% and >= 1 ms | | 9 | 3 |

Against main (`c179`): 40 requests faster by >10% and >= 1 ms, none slower. The nine (per-call minimum, ms):

| request | `c170` | main `c179` | branch `c180` | cold JS |
|---|---|---|---|---|
| `149/patho/long-code-10000000` | 113.4 | 180.4 | 128.0 | 32,819 |
| `149/patho/long-display-10000000` | 69.2 | 95.3 | 65.7 | 771 |
| `148/imp-wide-intersect-50` | 135.4 | 149.4 | 117.5 | 1,419 |
| `149/patho/long-regex-1000000` | 99.4 | 111.2 | 85.7 | 110.8 |
| `149/search/cs-name-contains` | 66.4 | 74.8 | 64.2 | 161.2 |
| `149/patho/ws-inner-20m` | 26.7 | 35.0 | 35.0 | 123.4 |
| `149/patho/ws-lead-20000000` | 28.6 | 34.2 | 34.5 | 121.6 |
| `148/sct-module-intl` | 5.2 | 9.6 | 5.4 | 29.3 |
| `149/patho/long-code-1000000` | 7.6 | 8.7 | 8.0 | 1,841 |

Seven of the nine are at or below `c170`. Still slower than `c170`: `long-code-10000000` 128 ms (SQLite's
faults, back to back as well), and the two 20 MB whitespace bodies, 35 ms against 27-29. Those two do not
fault on the branch (0-28 faults after a pause in the probe); `perf` puts 62% of `ws-inner-20m` in
serde_json skipping whitespace between keys and 21% in `http::duplicates::find`, neither changed since `c170`.
Why `c170` took 27 ms on them is not known (its binary is gone; task 178 measured 27.5 ms on main back to back in
its own session, so it may be the session).

The largest drops against main beyond the nine (large expansions, validations and uploads; that these are the
same faults is inferred, they were not counted in this run): `rep-tx-resource-100000` 1,099 -> 976 ms, `vc/cc-mixed-5000` 569 -> 449, `cs500000-vc-repeat`
508 -> 433, `imp-diamond-14` 305 -> 251, `listed-50000-absent` 202 -> 150, `imp-chain-big-1` 126 -> 95.

## Load, 4 CPUs / 16 GiB

Task 171's scope and scripts (answer reuse on, as there), main and the branch alternated; `scale.sh` full
levels once, 16 and 64 connections twice; Health Samurai FS01, EX04 and EX08 at 1, 10 and 50 users twice;
memory is the scope's (`memory.current`). Requests a second (200s), median / 99th-percentile ms:

| mix, connections | main | branch |
|---|---|---|
| cheap, 1 | 2,661/s, 0.3 / 0.7 | 2,825/s, 0.3 / 0.7 |
| cheap, 4 | 12,107/s, 0.3 / 0.8 | 12,821/s, 0.3 / 0.7 |
| cheap, 64 | 24,024 / 23,942/s, 2.6 / 5.4 | 24,074 / 24,111/s, 2.6 / 5.5 |
| cheap, 256 | 24,154/s, 10.5 / 15.1 | 24,292/s, 10.4 / 15.1 |
| expand, 1 | 351/s, 0.6 / 21.1 | 504/s, 0.5 / 12.9 |
| expand, 4 | 1,465/s, 0.9 / 18.9 | 1,609/s, 0.7 / 18.0 |
| expand, 64 | 1,854 / 1,853/s, 31.4 / 98.7 | 1,908 / 1,931/s, 30.3 / 89.8 |
| expand, 256 | 1,783/s, 136 / 283 | 1,830/s, 133 / 239 |
| replay, 1 | 2,624/s, 0.2 / 4.4 | 3,148/s, 0.2 / 3.5 |
| replay, 64 | 20,421 / 20,303/s, 2.8 / 7.9 | 20,376 / 20,528/s, 2.8 / 8.0 |
| replay, 256 | 19,951/s, 12.1 / 23.4 | 19,818/s, 12.2 / 23.0 |
| HS EX04, 1 user | 70 / 74/s | 109 / 106/s |
| HS EX04, 50 users | 451 / 445/s | 455 / 453/s |
| HS EX08, 1 user | 715 / 714/s | 990 / 1,012/s |
| HS EX08, 50 users | 5,920 / 5,936/s | 5,900 / 5,935/s |
| HS FS01, 50 users | 4,407 / 4,278/s | 4,238 / 4,352/s |

With few connections the branch is faster (a request lands on the thread that ran the last one, with its
caches and arena warm); from 16 connections up every pool thread is busy and the two are within 4% of each
other in both directions (expansions at 64 connections +3-4% on the branch, FS01 at 50 users -4% / +2%).

Memory, MiB (scope):

| | main | branch |
|---|---|---|
| scaling run: idle at start | 279 / 282 | 434 / 440 |
| scaling run: at the end of the floods / peak | 417 / 783; 375 / 821 | 1,296 / 1,299; 1,191 / 1,192 |
| scaling run: 70 s after the floods | 323 / 328 | 310 / 310 |
| HS (3 tests): idle at start | 302 / 314 | 457 / 460 |
| HS: at the end / peak | 407 / 1,300; 403 / 1,268 | 1,985 / 2,024; 1,939 / 1,964 |
| HS: 70 s after | 393 / 392 | 391 / 388 |
| task 157's upload plateau (RSS, `trio.sh`): highest | 1,093 / 1,127 | 991 / 980 |
| the same, after 60 s idle | 653 / 651 (`LazyFree` 6-10) | 1,144 / 1,133 (`LazyFree` 484-503) |
| the same, after 75 s idle | 651 | 650 (`LazyFree` 1) |

- The extra memory is pages offered back with `MADV_FREE` and not taken: at the end of the second scaling run
  the branch's scope had 1,178 MiB anonymous memory, of which 914 MiB in `inactive_file` (where the kernel puts
  lazily freed pages; it takes them first when memory runs short), against 362 / 62 MiB on main. Active
  anonymous memory was 263 MiB on the branch, 300 on main.
- Under a 1 GiB limit (`MemoryMax=1G`, cheap and expansions at 64 connections): no OOM kill, the branch at
  976 MiB (the kernel took the rest), 24,262 cheap and 1,915 expansions a second against main's 24,226 and
  1,827 (main at 554 MiB).
- Idle at start is ~150 MiB higher on the branch, measured 10 s after start: start-up's freed memory (loading
  the manifest) presumably stays offered until the first minute without requests ends (inferred, not counted).
- The idle return comes 60-65 s after the last request (checked every 5 s), not at 60 s exactly: the upload
  plateau still held 484-503 MiB `LazyFree` at 60 s and 1 MiB at 75 s.

## Tried and dropped

- `narenas:1` (one arena for every thread), with main's decay: `sct-module-intl` 6.9 ms after 10 s idle (0
  faults) but `long-code-10000000` 199 / 183 ms and 43,517 / 31,245 faults after 1.5 / 10 s, `long-regex`
  135 / 126 ms, `cs-name-contains` 85 / 88 ms: the page return still faults. Not tried under load: the pool
  order gives each sequential request one arena without sharing one between threads.
- `dirty_decay_ms:-1` (pages never offered back) with main's pool: `imp-wide-intersect-50` 150 ms, 21,000
  faults after a pause (other threads' arenas); with the pool order 116-118 ms but `long-regex-1000000` faulted
  3,400-3,900 pages a send even back to back; and dirty pages count as process memory the kernel cannot take.
- Equal dirty and muzzy decay with the background thread (`5000/5000`, `10000/10000`, on the branch's pool):
  fine after 1.5 s (`long-display-10000000` 70 ms) but after 10 s `long-display-10000000` 104-110 ms with
  21,900-25,400 faults, `long-code-10000000` 192-205 ms: the background thread's early purge (above) applies
  to these too.
- Not tried: `percpu_arena` (task 178: no fewer faults), `tcache:false` (task 179 measured it on top of
  `narenas:1`; with the pool order the thread cache is the same thread's), reusing per-worker buffers or
  removing the large allocations (with both changes the nine are fault-free except SQLite's part of
  `long-code-10000000`, so nothing is left for them to remove after a pause).

## Verified and inferred

- Verified: the thread that ran each send and its faults (per-thread `/proc` counters); the immediate
  `MADV_DONTNEED` after `MADV_FREE` (strace); that `MADV_FREE` reuse does not fault (40 MiB test); bodies
  byte-equal main vs branch on every probe send; the idle return (LazyFree 484 -> 1 MiB, faults after 70 s
  idle); gate `c180` on `5cc557b`: `cargo fmt --check` 0, `cargo clippy --release --all-targets -D warnings`
  0, `cargo test --release --locked --all-targets -- --include-ignored` 646 passed, 0 failed (645 + the new
  pool test), corpus 43 R4 / 3 R5 differing vs JS (metadata and the 3 known expansions), 0 of 3,534 differing vs
  the previous Rust, official R4 1903/24/8, R5 1919/8/8; the gate's binary has the same sha256 (`149dacd1…`)
  as the one timed here.
- Inferred: the jemalloc mechanism for the early purge (from its source and the strace pattern, not traced
  inside jemalloc); that the 819-run gains beyond the nine come from the same faults (not counted per request in
  that run); that the kernel takes the offered pages before any OOM under a limit (seen once, at 1 GiB, not
  under a burst near the limit).
- The 10 s pause is shorter than the idle return's 60 s; a server that is idle for more than a minute pays
  the faults once on its next request, as main does after every pause.

Scripts and small results: `benchmarks/task180/` (`scripts/probe.py`, `probe.sh`, `wrap.sh`, `tabprobe.py`,
`tabload.py`, `all.sh` with its `scale.sh` / `hs.sh` / `mm.sh`, which are task 171's and task 178's with a
70 s idle reading added, `pf.py` for the fault profile, `madv_free_reuse.py` for the 40 MiB test; `results/` the
probe sessions `p1`-`p7` and `idle70`, `load.json`, the upload plateau logs `mm-*.log`, `tab-c180.txt`).
