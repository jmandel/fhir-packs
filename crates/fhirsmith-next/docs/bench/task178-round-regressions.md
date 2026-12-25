# Requests the 172-177 round made slower (task 178)

Branch `task178-round-regressions`, one code commit on `013b192` (`src/main.rs`, the jemalloc options).

## Cause: memory handed back after 1 s is faulted in again

Every listed request was slower for one reason: task 172's jemalloc options handed unused pages back
to the kernel (`MADV_DONTNEED`) about 1 s after they were freed, and allocations over 8 MiB went to
jemalloc's separate "oversize" arena, which hands its pages back as soon as they are freed. A request
that comes after a pause then faults its working memory in again, at about 1.5-2 µs per 4 KiB page
(kernel time, zeroing included). glibc kept freed memory in the process, so the binary before the
round did not pay this. In the 819-request run, rounds of the same request are minutes apart, so on
the jemalloc binary every round of every request ran with its memory handed back.

- **Pause or no pause.** In one session, c170 (`555b974`) against main (`013b192`) with requests
  sent back to back, none of the listed requests was clearly slower apart from the CodeSystem
  searches and `long-code-10000000` (run `ab1`, below). With a 1.5 s pause before every send
  (`ab2gap`), all of them were slower, by about the amounts in the c177 run.
- **Page faults counted** (`probe.py`: one warm-up send, 3 s idle, a timed send, then back-to-back
  sends; minor faults of the server process, all threads). After the pause, main:
  `sct-module-intl` 11.1 ms with 3,158 faults (c170: 6.2 ms, 0 faults); `sct-inactive-true` 3.7 ms,
  923 faults (2.7 ms, 318); `ws-inner-20m` 46.0 ms, 10,772 faults (33.0 ms, 1); `search/cs-all`
  92.2 ms, 16,944 faults (64.3 ms, 54). Back to back, main was level or faster on each: 5.2, 1.7,
  28.4 and 71.8 ms.
- **Bisect.** c174 (`404993d`, tasks 174 and 175 on glibc) against c172 (`d318fa8`, the jemalloc
  commit alone), 1.5 s pause: c172 reproduces every row (`sct-module-intl` 5.0 -> 5.9, `cs-all` 63.8
  -> 91.4, `long-code-10000000` 134 -> 208, `ws-inner-20m` 32.8 -> 46.2, `sess-start-100k` 122 ->
  149, `lnc-status-active-c10` 2.1 -> 3.5 ms). Back to back with the pages kept 10 s
  (`_RJEM_MALLOC_CONF=dirty_decay_ms:10000,muzzy_decay_ms:10000` on the jemalloc binaries), each
  step of the round was level on the listed requests (c170 -> c174, tasks 174 and 175; c172 -> c173
  (`e6f8c9b`), 173; c173 -> main, 177) except c174 -> c172, the jemalloc commit, where the 1-10 MB
  bodies stayed slower (`long-code-10000000` 142 -> 163, `long-loinc-code-1000000` 4.9 -> 6.9 ms):
  their allocations over 8 MiB go to the oversize arena, whose pages go back at once whatever the
  decay. So no code change of 173-177 caused
  these; guesses (c) and (d) of the task (175/177 for `sess-start-100k`, the searches) are not it.
- **Guess (a), buffers copied when they grow:** not it. `body::read` already reserves the declared
  length once half the body is in; the large-body rows recover with the allocator options alone.

## Fix: keep freed pages offered, not taken, for up to 60 s

`background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:60000,oversize_threshold:0`
(was `...,muzzy_decay_ms:1000`). After 1 s a freed page is still offered back, now with `MADV_FREE`:
the kernel takes it whenever it needs memory, and until it does the process reuses it without a fault;
over 60 s it is handed back for good. Large allocations stay in the thread's own arena, under the
same rule. No code other than the option string changed.

Single requests, per-call minimum ms (5 rounds; 7 for the 148 rows), Rust servers alone in
`trio.sh` (`SIDECAR=off NOJS=1`, answer reuse off). "Pause" = 1.5 s before every send, the setting
that reproduces the c177 run; c170 was run in both pause sessions (c170 vs main, c170 vs branch),
the c170 column is the first. "Back to back" = main and branch in one session.

| request | c170 run | c177 run | c170, pause | main, pause | branch, pause | main, back to back | branch, back to back |
|---|---|---|---|---|---|---|---|
| `149/patho/long-code-10000000` | 113 | 180 | 122.5 | 196.4 | 152.8 | 179.7 | 169.6 |
| `149/patho/long-code-1000000` | 7.6 | 13.5 | 7.2 | 11.0 | 8.8 | 8.8 | 7.8 |
| `149/patho/long-loinc-code-1000000` | 4.6 | 9.0 | 4.7 | 9.6 | 5.2 | 5.2 | 5.9 |
| `149/patho/long-display-1000000` | 5.9 | 8.0 | 4.7 | 9.0 | 5.1 | 5.2 | 4.3 |
| `149/patho/ws-lead-20000000` | 28.7 | 49.3 | 33.5 | 46.3 | 29.9 | 31.1 | 28.1 |
| `149/patho/ws-inner-20m` | 26.7 | 38.2 | 33.1 | 45.4 | 27.5 | 27.5 | 27.2 |
| `149/patho/long-regex-1000000` | 99 | 117 | 100.9 | 136.8 | 105.5 | 114.6 | 100.7 |
| `149/upload/sess-start-100k` (1 round) | 125 | 179 | 130.3 | 157.2 | 125.1 | 145.9 | 132.7 |
| the same, 5 rounds (`-r5`, a new session each) | | | 107.4 | 147.9 | 128.2 | 125.2 | 98.8 |
| `149/search/cs-all` | 67 | 80 | 62.5 | 90.4 | 65.9 | 62.9 | 63.5 |
| `149/search/cs-name-contains` | 66 | 84 | 62.1 | 92.7 | 74.4 | 85.2 | 64.1 |
| `149/search/cs-status` | 71 | 79 | 65.5 | 95.2 | 78.5 | 87.5 | 73.0 |
| `149/search/cs-content` | 72 | 87 | 61.5 | 88.1 | 71.3 | 62.5 | 61.8 |
| `148/sct-module-intl` | 5.2 | 10.5 | 5.1 | 11.2 | 6.5 | 5.0 | 5.8 |
| `148/imp-wide-intersect-50` | 135 | 153 | 141.6 | 150.4 | 119.4 | 126.9 | 131.2 |
| `148/imp-wide-intersect-10` | 112 | 128 | 119.4 | 129.6 | 96.5 | 98.6 | 106.8 |
| `148/imp-diamond-1` | 33.8 | 37.4 | 34.3 | 35.6 | 28.5 | 28.0 | 27.4 |
| `148/sct-inactive-true` | 1.7 | 3.1 | 1.9 | 3.8 | 1.9 | 2.2 | 1.6 |
| `148/lnc-status-active-c10` | 2.0 | 3.9 | 2.1 | 2.9 | 2.1 | 2.3 | 2.4 |
| `148/ecl-and-desc-10` | 1.8 | 3.1 | 1.8 | 3.3 | 1.8 | 1.6 | 1.6 |
| `148/ecl-and-desc-40` | 1.8 | 3.0 | 2.2 | 2.6 | 2.1 | 2.0 | 1.7 |
| `148/sct-isa-138875005-c100` | 1.5 | 2.6 | 1.7 | 2.5 | 1.8 | 1.5 | 1.4 |
| `148/sct-isa-138875005-c1000` | 2.9 | 4.0 | 2.8 | 3.7 | 2.9 | 2.5 | 2.5 |
| `148/ecl-or-desc-10` | 9.8 | 11.2 | 10.5 | 11.3 | 10.0 | 9.7 | 9.9 |
| `148/ecl-or-paren-10` | 9.5 | 11.3 | 10.2 | 11.5 | 10.0 | 10.0 | 9.4 |

Back-to-back numbers move by 10-30% between sessions for the 60-200 ms requests (`long-code-10000000`
on c170: 121-213 ms across this task's sessions; glibc itself faults 5,000-40,000 pages a send on it).

After 20 s idle (`probe.py`, one timed send, faults in brackets): main `sct-inactive-true` 3.9 ms
(1,067), `sct-module-intl` 7.2 (582), `ws-lead-20000000` 46.0 (8,946), `cs-all` 95.5 (17,562),
`sess-start-100k-r5` 148 (28,304); the branch's options (set through `_RJEM_MALLOC_CONF` on main) 3.2 (543), 6.2 (9), 29.7 (0), 71.3 (2,721),
115 (7,550); c170 3.1, 6.2, 36.2, 64.7, 148.

**What the change costs.** Throughput, 4 CPUs / 16 GiB, 64 connections, answer reuse off, main and
branch alternated twice (calls a second): cheap mix 24,450 / 24,157 -> 24,144 / 24,008; `$validate-code`
55,092 / 54,601 -> 54,224 / 54,554; `$lookup` 17,165 / 16,986 -> 16,876 / 16,863 (within the run-to-run
spread; task 176's reference: 23,780, 54,100, 16,750). Memory after those floods, the scope's: 256 /
255 -> 259 / 261 MiB, the same after 60 s idle. Task 157's upload plateau (16 uploads of 17 MB, 4
whole-system validations of 5.6 MB uploads, 4 CodeableConcepts of 1,000 codings; RSS / anonymous MiB):
highest 968 main, 1,108 branch, 1,224 c170; just after it 631 / 228 main, 920 / 517 branch (255 of
it offered back, `LazyFree`), 1,224 / 821 c170; after 60 s idle 631 / 227 main, 631 / 228 branch,
1,224 / 821 c170. So the branch holds an upload burst's memory up to a minute longer than main (as
pages the kernel may take), and returns it all by then; glibc never did.

## What is left

- **CodeSystem searches, `long-code-10000000`**: after a pause still 4-13 ms (searches) and about
  30 ms (`long-code-10000000`) above c170 in the pause session; back to back they are level or
  faster (`ust.py`, 20 back-to-back sends after warm-up: `cs-all` 63.4 c170 / 66.2 branch, user CPU
  64.0 / 61.5 ms, system 5.5 / 11.5 ms, 31 / 2,298 faults a send; `long-code-10000000` 213 / 162).
  The extra is still page faults (system time), about 2,300-4,000 a search (9-16 MB of
  `serde_json::Value` nodes from reading every CodeSystem, `rest_hits`). Two settings remove most of
  them, measured, not taken: `dirty_decay_ms:10000` (search faults 2,300 -> 700 a send, `cs-all`
  63.4 ms, level with c170) raised the upload plateau's highest RSS from 1,108 to 1,531 MiB (glibc
  1,224); `muzzy_decay_ms:-1` (offered pages never taken back by jemalloc itself) made every listed
  row level with or faster than c170 even after 20 s idle, but left 1,056 MiB anonymous (831
  `LazyFree`) after the plateau for good. Neither is worth a few ms on 60 ms searches; the searches'
  own cost is building a `Value` of every CodeSystem per search.
- Not taken either: `percpu_arena:percpu` (no fewer faults), `narenas:1` (fewer faults, one arena
  for all workers: not tried under the floods).

## Verified and inferred

- Verified: bodies byte-equal (masking expansion ids and timestamps, the server's port and the
  session id) between c170, main and the branch on every request timed here (25 requests, all
  sessions); `cargo fmt --check`, `cargo clippy --release --all-targets -- -D warnings`, `cargo test
  --release --locked --all-targets -- --include-ignored` with the `editions-t1/fixtures` directory:
  645 passed, 0 failed; the options in effect (`_RJEM_MALLOC_CONF=stats_print:true`:
  `opt.muzzy_decay_ms: 60000`, `opt.oversize_threshold: 0`); fault counts per request (`/proc`
  minflt of all the server's threads).
- Inferred: that the fault cost (about 1.5-2 µs a page) is all of the difference after a pause: system
  time and faults move together in every measurement, user CPU does not, but kernel time was not
  profiled (perf here samples user space only). That jemalloc's `MADV_FREE` reuse avoids faults only
  while the kernel has not taken the page: this box had 40 GB free, so none were taken.
- Machine: THP `always` here; the VM's setting is not known. The c177 run had cold JS between the
  Rust calls; these sessions did not (`NOJS=1`), and the 1.5 s pause stands in for that gap.

Scripts and small results: `../.agent-scratch/fhirsmith-next/task178/` (`scripts/ab.sh`, `both.sh`,
`b148g.py` / `b149g.py` = task 163's benchmark scripts with a `GAP` pause, `tab.py`, `probe.py`,
`ust.py`, `pf.py`, `tput.sh`, `mm.sh`; `logs/`, `results/`).
