# Requests still slower than cold JS

All 819 requests of tasks 148 and 149, timed on main after the performance round (tasks 172-178) against the JS
engine started cold, with answer reuse off. Measured 2026-12-01 (task 179, run `c179`); compared with the binary
before the round (run `c170`) and the binary before task 178 (run `c177`), both timed the same way on 2026-11-30.

Task 180 (branch `task180-arenas`, run `c180`, 2026-12-01, the same method) re-ran all 819 on its binary: the
request pool wakes the thread that became free last, and jemalloc no longer hands offered pages back within a
second (a thread of the server returns them after a minute without requests). Its column is added to the summary
and to section B; sections A and C are as measured in `c179` (in `c180` `ndc-all-o100000` took 0.94 ms and
`vs-name-rep-2` 0.94 ms, under the 1 ms threshold; the other seven rows of A are within 4% of `c179`). Details:
`docs/bench/task180-arenas.md`.

## Method

- **Servers**, on the replay manifest (`config/replay.t1.local.json`), loopback only: Rust (CPUs 1,7) and JS
  FHIRsmith `5ae37b26` (`task160/js`, unmodified, Node 24) started by `task163/scripts/js405.py` with `JS_NOCACHE=1`,
  so JS keeps no expansion between requests (CPUs 4,10). `task163/scripts/trio.sh` starts both under the heavy lock;
  SCHED_IDLE spinners keep the clocks up; the client runs on CPU 2.
- **Rounds**: task 148's `bench148.py` for the 413 `$expand` requests (5 rounds, 3 for calls over 1 s, the targets in
  rotating order, each round's POSTed value set retitled so JS cannot reuse an expansion; text searches preceded by
  fillers that push JS's 8-entry search cache) and task 149's `bench.py` for the 406 others (5 rounds). Numbers are
  per-call minimums in ms. Between two rounds of the same request a server waits while the other server answers, from
  under a second to several minutes for the long requests.
- **Answer reuse off** (`FHIRSMITH_ANSWER_REUSE=off`): the Rust server's reuse layers (`src/reuse.rs`: listed-code
  ordinals, filter sets, upload indexes recognised when re-sent) would otherwise answer rounds 2-5 partly from
  memory, and the minimum would measure that, not the computation.
- **Binaries**: main = `09e43a7`, the code of main `e1703c5` (`task147/server-c178`, sha256 `dbafa1ec…`; run from a
  copy, since deleted); `c177` = `19925a1` (tasks 172-177); `c170` = `b3f1a2c` (before the round).
- **Threshold**: "slower than JS" = more than 1.1x JS's minimum and at least 1 ms.
- Command: `cd task163 && FHIRSMITH_ANSWER_REUSE=off RS0=<binary> NORS1=1 scripts/runA.sh c179`; per-request minimums
  in `task163/runs/c179-148-*/calls.ndjson` and `task163/results/c179/149-*.ndjson`; tabulated by
  `benchmarks/task179/scripts/tab179.py c179 c177 c170`. (Paths under `../.agent-scratch/fhirsmith-next/`.)

## Summary

| | before the round (`c170`) | tasks 172-177 (`c177`) | main (`c179`) | task 180 (`c180`) |
|---|---|---|---|---|
| requests faster than cold JS (of 819) | 789 | 801 | 800 | 804 |
| median Rust time / JS time | 0.36 | 0.33 | 0.33 | 0.33 |
| sum of the 819 minimums, Rust / JS | 26.4 s / 329 s | 22.1 s / 324 s | 20.8 s / 323 s | 19.0 s / 324 s |
| slower than JS by >10% and >= 1 ms | 26 | 10 | 9 | 7 |
| of those, JS answers an error (431/500) and Rust 200 | 13 | 8 | 7 | 6 |
| slower than `c170` by >10% and >= 1 ms | | | 9 | 3 |

- Nine requests are slower than JS. Seven are requests JS answers with an error and Rust with an answer. The two
  where both answer 200: a LOINC page with ten designation languages (`lnc-desig-langs-c1000`, 49.6 ms against 39.2)
  and an NDC page at offset 100,000 (`ndc-all-o100000`, 1.04 ms against 0.87, on the threshold).
- `rep-property-100000` (a `$lookup` with 100,000 `property` parameters) is no longer slower: 77 ms against JS 88
  (JS 75-88 ms across runs, so level).
- Against the binary before the round, 194 requests are faster by >10% and >= 1 ms and 9 are slower, all still faster than JS
  or level; the cause is memory faulted in again after a pause (task 178's finding; fault counts measured here on five
  of the nine, section B).

## A. The requests still slower than cold JS

Per-call minimum, ms.

| request | before the round | c177 | main | cold JS | status Rust / JS | why |
|---|---|---|---|---|---|---|
| 148/refine-two-attrs-dis | 106.3 | 93.1 | 91.6 | 6.3 | 200 / 500 | grouped wildcard refinement: Rust reads about 160,000 link rows for 64,000 candidates; JS fails ("Maximum call stack size exceeded") in 6 ms |
| 148/sct-ecl-refine-two | 108.2 | 93.7 | 93.6 | 10.5 | 200 / 500 | the same shape under another focus concept |
| 149/search/vs-many-params | 4.7 | 2.6 | 2.8 | 0.4 | 200 / 431 | a ValueSet search with `name` repeated; JS refuses the URL (header too large) before searching |
| 149/extra/vs-name-rep-2000 | 3.3 | 2.2 | 2.2 | 0.4 | 200 / 431 | `name` repeated 2,000 times; JS refuses the URL |
| 149/extra/cs-url-rep-2000 | 2.2 | 1.9 | 1.9 | 0.5 | 200 / 431 | `url` repeated 2,000 times; JS refuses the URL |
| 149/extra/cs-url-rep-1000 | 1.3 | 1.1 | 1.1 | 0.3 | 200 / 431 | the same, 1,000 times |
| 149/extra/vs-name-rep-2 | 2.0 | 1.0 | 1.0 | 0.5 | 200 / 500 | a ValueSet search with two `name` values; JS answers 500 |
| 148/lnc-desig-langs-c1000 | 56.2 | 48.8 | 49.6 | 39.2 | 200 / 200 | see below |
| 148/ndc-all-o100000 | 1.1 | 0.9 | 1.0 | 0.9 | 200 / 200 | see below |

- **Grouped wildcard refinement** (`< 404684003 : { 363698007 = *, 116676008 = * }` and the same under 64572001).
  Rust narrows the candidates by the has-property postings of both attributes, then reads their links of the two
  properties by (concept, attribute) and checks the groups. What is left is SQLite reading about 160,000 link rows:
  the same statement takes 56 ms in the sqlite3 shell (task 173, `docs/bench/task173-search-ecl.md`, item 3). JS
  narrows the same way (`engine/evaluate.js:601 _group` -> `store.js:835 linksFrom`) and then overflows its stack;
  where exactly is inferred, not traced. There is no JS answer to compare with.
- **Searches with a repeated parameter** (5 requests). JS answers 431 when the request line exceeds Node's header
  limit and 500 on `name=x0&name=x1`; Rust answers each search (1-3 ms, the search over the registry's value sets or
  code systems). The 431 and 500 are JS's statuses as measured; the reasons (Node's 16 KiB header limit, a repeated
  `name` reaching code that expects one value) are inferred from the statuses, not traced in JS.
- **LOINC page with ten designation languages** (`lnc-desig-langs-c1000`: the LOINC CLASS filter, 1,000 rows, ten
  `designation` languages). Task 173 profiled it (item 4): SQLite is 12% of the request; the rest is building and
  filtering every designation of every row as a `serde_json::Value` (all languages are built, the ten asked for are
  kept later in `indexed::designation_matches`). Task 174's typed answers did not move it (54.8 -> 55.3 ms in its
  own run), and task 176 found typed facts (the edition's facts without `Value`) worth 8-9% for a rewrite of the rule
  code, not done. JS reads the 1,000 rows and then all their designations with one statement per 2,000 rows
  (`store.js:750 designationRows`) and builds plain objects.
- **NDC page at offset 100,000** (`ndc-all-o100000`, 10 rows): 1.04 ms against 0.87; 0.94 ms in the `c177` run, under
  the threshold. JS walks the stored order arrays (`engine.js:172`) and reads the 10 rows; Rust spends about 0.2 ms
  more in work every request does. Not profiled; within the run-to-run spread of a 1 ms request.

Close to JS but not over the threshold: `ecl-or-desc-5` 9.8 against 9.2 ms; `long-regex-1000000` 111 against 110
(Rust 422, JS 200); `ndc-all-o1000000` 0.99 against 0.95; `accept-language-10k` 0.9 against 0.3 (JS 431, under 1 ms).

**No longer slower than JS since before the round** (before -> main, JS):

| request | before the round | main | cold JS | what changed |
|---|---|---|---|---|
| 149/upload/sess-lookup-100k | 103.7 | 0.2 | 0.5 | a session-held resource keeps its index whatever the reuse switch says (task 175) |
| 149/upload/sess-vc-100k | 106.5 | 0.3 | 0.8 | the same |
| 149/upload/sess-vv-100k | 97.4 | 0.3 | 0.6 | the same |
| 149/lsub/tr-inline-50000-last | 118.1 | 42.7 | 76.2 | the request's own resource indexed without a copy (task 177) |
| 149/lsub/tr-inline-10000-last | 22.0 | 7.6 | 15.3 | the same |
| 149/upload/chain10000-subsumes | 36.8 | 23.3 | 34.7 | each supplied concept found once in the walk (task 177) |
| 149/upload/nest200-vv-isa | 2.1 | 0.6 | 0.6 | the same walk; the 200-deep refusal now at JS's time |
| 149/upload/nest200-subsumes | 2.1 | 0.7 | 0.8 | the same |
| 149/patho/rep-property-100000 | 109.2 | 77.3 | 87.8 | jemalloc (task 172); the rest is serde_json reading 100,000 parameters (task 177) |
| 149/extra/vs-name-rep-10, -100 | 1.2, 1.1 | 0.7, 0.8 | 0.4, 0.6 | under 1 ms now (JS answers 500) |

## B. Requests slower than before the round

Nine requests are slower on main than on the binary before the round by more than 10% and at least 1 ms. Every one
is still faster than JS or level with it. Per-call minimum, ms:

| request | before the round | c177 | main | task 180 (`c180`) | cold JS | in task 178's report |
|---|---|---|---|---|---|---|
| 149/patho/long-code-10000000 (a 10 MB code) | 113.4 | 180.0 | 180.4 | 128.0 | 32,587 | yes, as left: about 30 ms above c170 after a pause |
| 149/patho/long-display-10000000 (a 10 MB display) | 69.2 | 75.0 | 95.3 | 65.7 | 779 | no (its 1 MB form is; same cause, measured below) |
| 148/imp-wide-intersect-50 | 135.4 | 152.6 | 149.4 | 117.5 | 1,341 | yes, as fixed (119 ms after a pause in its run) |
| 149/patho/long-regex-1000000 | 99.4 | 116.7 | 111.2 | 85.7 | 110.3 (Rust 422, JS 200) | yes, as fixed (106 ms) |
| 149/search/cs-name-contains | 66.4 | 84.2 | 74.8 | 64.2 | 188.9 | yes, as left: searches 4-13 ms above c170 after a pause |
| 149/patho/ws-inner-20m | 26.7 | 38.2 | 35.0 | 35.0 | 127.4 | yes, as fixed (27.5 ms) |
| 149/patho/ws-lead-20000000 | 28.6 | 49.3 | 34.2 | 34.5 | 122.6 | yes, as fixed (29.9 ms) |
| 148/sct-module-intl | 5.2 | 10.5 | 9.6 | 5.4 | 29.3 | yes, as fixed (6.5 ms) |
| 149/patho/long-code-1000000 | 7.6 | 13.5 | 8.7 | 8.0 | 1,843 | yes, as fixed (8.8 ms) |

In `c180` three remain slower than `c170`: `long-code-10000000` (its remaining page faults are SQLite's, under
glibc, back to back as well) and the two 20 MB whitespace bodies, which no longer fault after a pause; their time
is serde_json skipping whitespace and the duplicate-key scan, code unchanged since `c170` (task 180).

The cause task 178 found applies to all nine: since task 172 the server uses jemalloc, which hands freed memory back
to the kernel, so a request that comes after a pause faults its memory in again (about 2 µs per 4 KiB page). Task
178 changed the options so that freed pages stay reusable for up to 60 s. In this run the rounds of one request are
often more than 60 s apart (cold JS answers in between), so part of the cost returns. Six of the nine are lower on
main than in `c177`; `long-display-10000000` is higher (its `c177` minimum came from one fast round: 75 ms, the
other four 116-125; on main 95-125).

Measured on main alone (task 178's `probe.py`: one send, an idle wait, one timed send, then back-to-back sends;
minor page faults of the server process):

| request | after 1.5-3 s idle | after 70 s idle | back to back |
|---|---|---|---|
| `long-display-10000000` | 86-109 ms, 13,600-28,300 faults | 125-126 ms, 35,500-35,900 faults | 59-64 ms, 0-80 faults |
| `sct-module-intl` | 10.1-11.4 ms, 2,600-3,600 faults | 12.0 ms, 3,700 faults | 4.9-5.3 ms, 2 faults |
| `ws-inner-20m` | 34-53 ms, 0-11,200 faults | 54 ms, 11,000-11,300 faults | 33-35 ms |
| `search/cs-name-contains` | 74 ms, 5,800-6,500 faults | 94-95 ms, 17,100-17,800 faults | 67-68 ms |
| `imp-wide-intersect-50` | 152 ms, 22,500 faults | 160 ms, 26,200 faults | 115-124 ms |

Back to back, `sct-module-intl` (4.9-5.3 ms) is at the c170 run's 5.2 ms.

What the faults after a short pause come from, measured with jemalloc's options set through `_RJEM_MALLOC_CONF`
(1.5 s idle unless stated, one timed send):

| options | `sct-module-intl` | `long-display-10000000` | `ws-inner-20m` |
|---|---|---|---|
| main's (pages offered back after 1 s, returned after 60 s) | 10.1-11.4 ms, 2,600-3,600 faults | 86-109 ms, 13,600-28,300 faults (3 s idle) | 34-53 ms, 0-11,200 faults |
| pages never handed back | 10.1 ms, 3,200 faults | 63 ms, 28 faults (3 s idle) | 36-47 ms, 15-7,500 faults |
| pages never handed back, one arena | 6.5 ms, 630 faults | 65 ms, 0-1,500 faults | |
| the same without the thread cache | 5.4 ms, 14 faults | 64-65 ms, 0-1,400 faults | |
| main's, one arena | 9.8 ms, 3,100 faults | 103 ms, 23,600-24,000 faults | 34 ms, 0-23 faults |

So two things fault after a pause: memory handed back (the 10 MB bodies: `long-display-10000000` loses its faults
when pages are never handed back), and a request served by a worker thread whose jemalloc arena has not held that
much memory yet (`sct-module-intl` keeps its faults with pages never handed back and loses them with one arena). The
second is not in task 178's report; it would show when the warm-up and the timed send land on different workers.
Measured on these three requests only; not tried under load, and no option was changed (this task makes no code
change). Task 178 found `narenas:1` gives fewer faults but did not try it under floods.

## C. What the round changed, before -> main

The largest drops of the per-call minimum (ms). Each task of the round checked its answers byte-equal before and
after; this run did not compare bodies between binaries.

| request | before the round | main | cold JS |
|---|---|---|---|
| 149/patho/rep-tx-resource-100000 | 1,572 | 1,099 | 1,979 |
| 149/vc/cc-mixed-5000 | 906 | 569 | 10,676 |
| 148/icd11-mms-c10000 | 1,023 | 798 | 4,062 |
| 148/icd11-mms-text-a | 464 | 251 | 592 |
| 149/upload/cs500000-vc-first | 690 | 501 | 1,362 |
| 149/upload/props10000-vc-lang-first | 525 | 366 | 566 |
| 148/sct-text-root-digit | 153 | 42 | 190 |
| 149/vcvs/listed-50000-present | 313 | 203 | 20,380 |
| 149/upload/sess-start-100k | 125 | 112 | 192 |

Task 178 alone (`c177` -> main) made 60 requests faster by >10% and >= 1 ms, 939 ms in all, most of it large
uploads, whose allocations over 8 MiB no longer go to jemalloc's separate arena that hands pages back at once:
`cs500000-vc-first` 575 -> 501 ms, `cs300000-vc-repeat` 345 -> 277, `sess-start-100k` 179 -> 112,
`chain50000-vv-isa` 176 -> 147.

## Verified and inferred

- Verified: the binary is the gate's build of `09e43a7` (no source change between it and main `e1703c5`; gate c178:
  645 tests passed, 0 of 3,534 replay bodies differing from the previous Rust, official suite unchanged); the server
  ran with `FHIRSMITH_ANSWER_REUSE=off` (read from its environment); all 819 requests answered on both servers, no
  deadline hit; the counts and sums of the `c177` and `c170` rows are recomputed by the same script from those runs'
  files; the jemalloc option string in the binary.
- Inferred: the reasons JS answers 431 and 500 (from the statuses and JS's code, not traced); that the remaining
  slowdowns against `c170` in this run are page faults (the fault counts are measured on five of the nine requests in
  the probe, not in the 819-request run itself); the arena explanation (from the option changes above, three
  requests).
- Single-request minimums of the 60-200 ms requests move by 10-30% between sessions (task 178); `ndc-all-o100000`
  crosses the threshold by 0.1 ms.
