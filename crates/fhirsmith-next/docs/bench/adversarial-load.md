# Many clients and hostile clients: Rust against the JS engine (task 150)

Measured 2026-11-28 on the 6-core / 12-thread, 62 GiB development box, loopback only. Rust: `task147/server-g2`
(sha256 `dc77e413…`, main `851f047`). JS: FHIRsmith `af19aea4` (sqlite-v2 engine, `task143/js`), one process as
`node server.js` starts it, in its default configuration and with its expansion cache off (`expansionCacheMaxCodes: 1`,
"JS no cache"). Both on the replay manifest (`config/replay.t1.local.json`) with CPT left out, HGVS validation off (no
outgoing call), and, from 09:10 on, NDC and the three ICD-11 databases left out of both (the JS launcher copies them
whole for each start and the disk had under 1 GB free; no mix and no recorded R4 call uses them). R4 only (a JS process
serves one release).

Unless a row says otherwise: each server pinned to CPUs 0-3 (four physical cores, their hyperthread siblings left idle);
the load generator on the other two cores (CPUs 4, 5, 10, 11). Rust then runs 4 workers and a queue of 64 (68 admission
slots); JS runs JavaScript on one thread and used 1.0-1.3 cores. "Cores" below is the server's CPU time divided by wall
time. "Typical" is the median; "longest" is the single slowest request of the run.

The JS documentation (`cluster.md`) says one `node server.js` process runs JavaScript on one core and that a
terminology server under load from many clients runs as `node cluster.js`: a master plus tx workers, by default
`min(physical cores, round(0.6 × vCPU))` (2 workers on 4 cores, 4 on 4 cores with SMT), behind nginx. The cluster was
not measured here (section 5); the single-process numbers below are JS as it runs by default, and the per-core figures
are the fair comparison of the engines.

Mixes (task150/data, built by `export_corpus.py` and `mixes.py`; every request answered 200 by both servers):

- cheap: 24 small GET calls: LOINC / SNOMED CT / RxNorm `$lookup`, CodeSystem `$validate-code` (LOINC, SNOMED CT, UCUM),
  ValueSet `$validate-code` on three THO value sets. Serially, Rust 0.2-0.9 ms each, JS 0.7-1.6 ms.
- expand: the 172 recorded R4 `$expand` calls both answer 200 without their session, plus 10 GET expansions (SNOMED CT
  hierarchies, UCUM common units, ISO 3166, a LOINC answer list, condition-code with count 200, ...). Serial sum of
  the fastest of three sends: Rust 504 ms, JS 1,003 ms.
- replay: the recorded corpus (3,531 R4 calls of 15 IG builds, 3 CPT calls left out), each client replaying whole
  builds in order with its own fresh sessions (a recorded cache-id is mapped to the id the server issues).

## 1. Where Rust does worse than JS

1. **More clients than admission slots are refused, and refusals cost throughput.** Rust has 68 slots on 4 CPUs (66 on
   the VM's 2). With 128 clients that send again at once on every answer (they ignore `Retry-After: 1`), Rust answers
   503 to 57,000-77,000 requests a second and its 200s fall: cheap 7,700 -> 5,700 req/s, expansions 750 -> 500,
   replay 10,100 -> 5,600; on 2 CPUs replay 6,100 -> 2,300. JS refuses nothing at 128 clients: every request is answered,
   a cheap call in 41 ms typical, a replay call in 59 ms typical and 2.8 s at worst, and its throughput stays flat
   (3,100 / 416 / 1,340 req/s). A client that honours `Retry-After` would see Rust's capacity unchanged; one that
   retries at once, or does not retry, sees errors JS would not give it.
2. **A cheap lookup is refused under overload.** In a 60 s flood of 25,000 cheap calls a second, Rust answered the
   probe (one LOINC `$lookup` every 100 ms) with 503 408 times out of 581; JS answered every probe, in 85 ms typical and
   413 ms at worst. In a flood of 2,000 expansions a second Rust refused the probe 66 times out of 589 (the slot kept
   for lookups does not help once the 64-request queue is full); JS answered it in
   338 ms typical, 545 ms at worst.
3. **Slow request bodies shut out every POST.** 80 clients that send POST headers and then one byte every 2 s take all
   68 body-read slots (`max_body_reads` = workers + queue): for 10 s, until `body_timeout_seconds` drops them with 408,
   every POST with a body got 503 at once (50 of the 50 POST probes in that window: a 0.8 ms UCUM `$validate-code`);
   GETs were not affected (1.7 ms). A client that reconnects every 10 s keeps all POSTs out; the IG publisher sends
   nearly everything by POST. JS was not affected by the same 80 clients (POST probe 1.6 ms typical, 15 ms at worst);
   it had not answered them either after 37 s.
4. **Memory taken by uploads and sessions is not given back.** After big uploads Rust's resident memory stays where the
   peak left it, and each further wave adds some (section 2, item 1); JS goes back down (2.6 GB peak, 1.6 GB after).
   After 7,200 sessions with uploads had expired, Rust stayed at 1.7 GB (anonymous 1.5 GB); JS fell from 1.9 GB to
   0.75 GB. New sessions on Rust reused the space (2,000 more added 30 MB), so this is retention, not a leak.
5. **Per core, cheap calls are no faster.** Rust at 4 CPUs uses 2.8 cores at most and answers 7,700 cheap calls a
   second: about 2,750 a second per core used. JS answers 3,100 on 1.06 cores: about 2,900 per core. On the expansion
   mix Rust does 285 a second per core (800 on 2.8 cores) against JS 205 with its cache and 150 without; on the replay
   3,600 per core against JS 1,330.
6. **Rust never uses all its CPUs.** 4 workers on 4 CPUs used 2.8-2.9 cores under every saturating mix (all of it in
   the `tokio-rt-worker` threads; the load generator was at 1 core, not the limit); 2 workers on 2 CPUs used 1.5-1.6.
   On 2 CPUs (the VM) expansions run one at a time ("expansion and batch work can use up to one fewer worker"): the
   expansion mix used 1.0 core of 2 and answered 260-290 a second at every client count from 2 to 64, against 790 on
   4 CPUs.
7. **Repeated costly expansions.** JS with its default cache answers a repeated condition-code expansion (count 200) at
   2,300-4,500 a second; Rust, which keeps no answers, computes it each time: 163 ms, 15 a second on 3 workers. Cold,
   JS takes 64 ms for the same call against Rust's 163 ms, and the LOINC text search `filter=blood` (count 1000)
   49 ms against Rust's 163 ms (JS's first one took 1.3 s). Under 4 or 16 clients sending these the two serve them at
   the same rate (Rust 15 a second on three cores, JS 15-20 on one).
8. **Opening sessions is slower.** 2,000 sessions each with a 16 KB CodeSystem upload: Rust 5.7 s (350 a second, its
   session database on disk), JS 2.3 s (870 a second, in memory).
9. **Idle connections are kept for ever.** Rust closed none of 1,000 idle keep-alive connections in 150 s, nor of
   1,000 connections that never sent a byte; 5,000 idle connections held 5,000 descriptors and about 95 MB. JS closed
   the idle keep-alive ones after 68 s (it too kept the silent ones for the 150 s measured).

## 2. Where Rust behaves badly in absolute terms

Most serious first.

1. **Upload memory is several times the documented body limit, and grows with each wave until the memory limit.** 16 clients each POSTing a
   28 MB `$validate-code` with a 380,000-concept CodeSystem at once: 9 fit the 256 MiB `max_body_memory_bytes`, 7 were
   refused, and resident memory went from 0.6 GB to a 3.4 GB peak (3.0 GB anonymous) for the 255 MB of bodies admitted.
   It did not come down. Further waves on the same process (4 CPUs, `task150/runs/host-rs4x`): after waves of 16 x 28 MB,
   16 x 28 MB, 16 x 28 MB and 64 x 4 MB, RSS stood at 3.4, 4.2, 4.5 and 4.8 GB (peak 4.9 GB). Under the VM's limits
   (2 CPUs, a systemd scope with `MemoryMax=5900M`, no swap; `runs/vm-rs2`): 2.4, 3.4, 3.8, 4.1 and 4.4 GB after five
   waves (cgroup peak 4.3 GB of 5.9), no OOM kill. Twelve waves on a fresh process under the same limits
   (`runs/vm-rs2w`, 16 x 28 MB and 64 x 4 MB in turn): RSS 2.6, 3.3, 4.1, 4.1, 5.0, 4.7, 5.3, 5.2, 5.3, 5.3, 5.4, 5.4 GB;
   from the third wave the scope sat at its 5.9 GB limit (cgroup `memory.peak` = `memory.max`, 5,280 `max` events: the
   kernel reclaiming inside the scope), with no OOM kill and every wave still answered as before (9 of 16 big ones, 64
   of 64 small), while the probe lookup waited up to 2.0 s. On the VM's 6 GB this is a process kept at the memory
   limit by one burst of uploads a minute. The documented limit counts body bytes only
   ("the parsed form of a body is not counted"); the parsed form is about twelve times the body.
2. **Refused uploads get a reset, not a 503.** Of the 7 uploads refused in each wave, 4-7 saw the connection closed
   while still sending (`BrokenPipeError` at the client after 0.3 s) instead of reading the 503 with `Retry-After`;
   1-3 read the 503. A client cannot tell this from a crashed server.
3. **Shedding under a retry storm halves goodput on 2 CPUs.** Section 1, item 1: replay 6,100 -> 2,300 req/s when
   128 clients retry at once. The server stays up and recovers at once when the load stops (probe 1.3 ms in the next
   second), but while it lasts most CPU goes to refusing.
4. **Uploads stall cheap calls on 2 CPUs.** While 16 big uploads were parsed on the 2-CPU Rust, the LOINC `$lookup` probe
   waited up to 1.7 s (0.8 s, 1.7 s, 0.9 s in the three 16 x 28 MB waves; 1.4 s and 0.9 s in the 64 x 4 MB waves; up to 2.0 s once
   memory was at the scope's limit). On 4 CPUs the worst was 0.14-0.37 s. Uploads are not expansion or batch work, so they can take every worker.
5. **Idle and silent connections are never closed** (section 1, item 9). 5,000 cost 95 MB and 5,000 descriptors;
   nothing bounds how many.
6. **One 3.4 s expansion in the 10-minute soak.** The longest of 220,346 expansions in the mixed soak (4 CPUs) took
   3.4 s; the typical one 7 ms and 99 in 100 under 52 ms. Not traced (the run kept no per-request log).

Not seen: no crash, no stall of the whole server, no growth under the 10-minute mixed load (section 3), no refusal
without `Retry-After`, no server past 20 GB (peak RSS of any Rust run 4.9 GB).

## 3. Scaling tables

Closed loop: N clients, each sending its next request as soon as the last is answered, 15 s per level after 2 s of
warm-up (`scripts/scale.sh`, `scripts/tables2.py`). req/s counts 200 answers; cores is the server's CPU use at that
level; "plus N/s 503" is the refusals a second.

### Cheap calls

| clients | Rust req/s (cores) | Rust typical / 99 in 100 / longest ms | JS req/s (cores) | JS typical / 99 in 100 / longest ms | JS no cache req/s (cores) | JS no cache typical / 99 in 100 / longest ms |
|---:|---:|---|---:|---|---:|---|
| 1 | 2,705 | 0.3 / 1 / 2 | 2,237 | 0.4 / 1 / 14 | 2,243 | 0.4 / 1 / 14 |
| 2 | 4,081 (1.6) | 0.4 / 1 / 3 | 2,611 (1.0) | 0.7 / 1 / 950 | 2,832 (1.1) | 0.7 / 1 / 15 |
| 4 | 7,035 (2.4) | 0.5 / 2 / 9 | 2,927 (1.1) | 1.3 / 4 / 15 | 2,937 (1.1) | 1.3 / 4 / 15 |
| 8 | 7,479 (2.8) | 1.0 / 3 / 15 | 3,054 (1.1) | 2.5 / 6 / 16 | 3,083 (1.1) | 2.5 / 6 / 18 |
| 16 | 7,823 (2.8) | 2.0 / 4 / 11 | 3,112 (1.1) | 5.0 / 9 / 20 | 3,064 (1.0) | 5.0 / 9 / 22 |
| 32 | 7,675 (2.8) | 4.1 / 6 / 13 | 3,108 (1.1) | 9.9 / 15 / 31 | 3,089 (1.1) | 10.0 / 15 / 41 |
| 64 | 7,706 (2.8) | 8.2 / 11 / 19 | 3,145 (1.1) | 19.7 / 28 / 46 | 3,070 (1.1) | 20.3 / 27 / 41 |
| 128 | 5,711 (2.7), plus 76,721/s 503 | 0.7 / 14 / 82 | 3,084 (1.1) | 41.1 / 54 / 70 | 2,959 (1.0) | 42.9 / 53 / 61 |

### Expansions

| clients | Rust req/s (cores) | Rust typical / 99 in 100 / longest ms | JS req/s (cores) | JS typical / 99 in 100 / longest ms | JS no cache req/s (cores) | JS no cache typical / 99 in 100 / longest ms |
|---:|---:|---|---:|---|---:|---|
| 1 | 273 (1.0) | 0.7 / 26 / 208 | 218 (1.2) | 0.9 / 51 / 73 | 192 (1.3) | 1.0 / 51 / 79 |
| 2 | 528 (1.9) | 0.7 / 27 / 208 | 225 (1.1) | 3.4 / 57 / 125 | 211 (1.3) | 3.6 / 63 / 129 |
| 4 | 786 (2.8) | 2.0 / 34 / 270 | 229 (1.1) | 13.5 / 87 / 158 | 212 (1.3) | 14.3 / 93 / 189 |
| 8 | 798 (2.8) | 6.5 / 49 / 388 | 220 (1.1) | 30.0 / 149 / 292 | 203 (1.3) | 31.9 / 175 / 299 |
| 16 | 814 (2.8) | 16.0 / 69 / 312 | 240 (1.1) | 56.3 / 209 / 724 | 194 (1.3) | 69.4 / 347 / 596 |
| 32 | 749 (2.8) | 36.6 / 167 / 333 | 298 (1.1) | 92.0 / 294 / 1,234 | 184 (1.3) | 138.2 / 732 / 1,866 |
| 64 | 748 (2.7) | 74.0 / 261 / 440 | 361 (1.1) | 151.6 / 395 / 1,523 | 187 (1.3) | 250.0 / 1,355 / 3,325 |
| 128 | 502 (3.1), plus 62,218/s 503 | 0.8 / 6 / 738 | 416 (1.1) | 198.0 / 503 / 2,476 | 193 (1.3) | 299.2 / 1,885 / 3,770 |

JS's rate rises past 16 clients only with its cache on: the same expansions arrive while earlier ones are kept.

### Recorded corpus, each client replaying whole IG builds with its own sessions

| clients | Rust req/s (cores) | Rust typical / 99 in 100 / longest ms | JS req/s (cores) | JS typical / 99 in 100 / longest ms | JS no cache req/s (cores) | JS no cache typical / 99 in 100 / longest ms |
|---:|---:|---|---:|---|---:|---|
| 1 | 2,162 (0.8) | 0.2 / 6 / 39 | 1,128 (1.2) | 0.3 / 11 / 53 | 1,104 (1.2) | 0.3 / 11 / 56 |
| 2 | 4,482 (1.5) | 0.2 / 5 / 46 | 1,257 (1.2) | 0.4 / 22 / 177 | 1,251 (1.2) | 0.4 / 21 / 194 |
| 4 | 8,097 (2.3) | 0.3 / 5 / 55 | 1,382 (1.2) | 0.6 / 35 / 181 | 1,290 (1.3) | 0.6 / 40 / 268 |
| 8 | 10,169 (2.8) | 0.5 / 6 / 60 | 1,434 (1.2) | 1.1 / 75 / 272 | 1,422 (1.3) | 1.1 / 73 / 259 |
| 16 | 10,298 (2.9) | 1.0 / 9 / 52 | 1,553 (1.1) | 2.5 / 170 / 422 | 1,474 (1.2) | 2.5 / 177 / 527 |
| 32 | 10,955 (2.9) | 1.1 / 23 / 74 | 1,523 (1.1) | 7.4 / 368 / 786 | 1,391 | 8.6 / 406 / 1,029 |
| 64 | 10,129 (2.9) | 1.3 / 53 / 98 | 1,449 (1.1) | 23.9 / 867 / 1,696 | 1,414 (1.2) | 24.9 / 919 / 1,734 |
| 128 | 5,569 (2.8), plus 56,902/s 503 | 0.8 / 31 / 117 | 1,338 (1.1) | 58.5 / 1,944 / 2,782 | 1,272 (1.1) | 59.9 / 1,805 / 2,972 |

The replay counts 404 and 422 answers the recorded calls also get serially as answered, not as failures.

### Rust on 2 CPUs (the deployment VM's count)

| clients | cheap req/s (cores) | cheap typical / 99 in 100 / longest ms | expand req/s (cores) | expand typical / 99 in 100 / longest ms | replay req/s (cores) | replay typical / 99 in 100 / longest ms |
|---:|---:|---|---:|---|---:|---|
| 1 | 1,837 | 0.4 / 1 / 3 | 258 | 0.7 / 24 / 198 | 2,186 | 0.3 / 6 / 35 |
| 4 | 5,318 (1.5) | 0.7 / 2 / 4 | 289 (1.0) | 8.4 / 185 / 231 | 5,827 (1.4) | 0.3 / 7 / 28 |
| 16 | 5,309 (1.6) | 3.0 / 5 / 12 | 282 (1.0) | 41.6 / 253 / 308 | 6,060 (1.4) | 0.5 / 29 / 56 |
| 64 | 5,269 (1.6) | 12.1 / 15 / 18 | 267 (1.0) | 206.7 / 598 / 698 | 6,073 (1.4) | 0.5 / 100 / 179 |
| 128 | 3,510 (1.5), plus 56,986/s 503 | 1.0 / 22 / 62 | 184 (1.6), plus 48,071/s 503 | 0.9 / 6 / 1,216 | 2,341 (1.4), plus 58,912/s 503 | 0.9 / 53 / 149 |

Full 8-level table: `task150/logs/t2.md`.

### What a cheap call waits behind slow ones

One client sends the LOINC `$lookup` of 718-7 (1.2 ms alone on both) every 50 ms while K clients send one slow call back
to back, 20 s (`scripts/hol.sh`, `scripts/holtable.py`). Lookup typical / longest ms; the background call's rate and
typical time beside it.

| behind | Rust: lookup typical / longest | Rust: background | JS: lookup typical / longest | JS: background | JS no cache: lookup typical / longest | JS no cache: background |
|---|---|---|---|---|---|---|
| nothing | 1.2 / 2 | | 1.2 / 5 | | 1.2 / 5 | |
| 1 LOINC text search `filter=blood` | 1.3 / 2 | 6.0/s, 163 ms | 43.5 / 53 | 20.6/s, 48 ms | 43.7 / 53 | 20.5/s, 49 ms |
| 4 of them | 1.4 / 5 | 15.6/s, 244 ms | 133 / 157 | 20.7/s, 191 ms | 144 / 153 | 20.2/s, 195 ms |
| 16 of them | 1.4 / 5 | 15.2/s, 1,049 ms | 452 / 511 | 20.1/s, 823 ms | 464 / 546 | 20.0/s, 831 ms |
| 1 SNOMED CT is-a 404684003, count 10,000 (0.95 MB) | 1.2 / 2 | 21.9/s, 42 ms | 30.1 / 61 | 7.5/s, 129 ms | 30.6 / 56 | 7.8/s, 126 ms |
| 4 of them | 1.2 / 7 | 61.0/s, 62 ms | 113 / 209 | 7.2/s, 545 ms | 108 / 154 | 7.5/s, 531 ms |
| 16 of them | 1.2 / 6 | 63.1/s, 250 ms | 446 / 536 | 7.2/s, 2,168 ms | 446 / 479 | 7.5/s, 2,049 ms |
| 1 condition-code expansion, count 200 | 1.3 / 11 | 6.0/s, 163 ms | 0.9 / 88 | 2,312/s, 0 ms (kept) | 13.5 / 56 | 15.5/s, 64 ms |
| 4 of them | 1.5 / 12 | 14.6/s, 250 ms | 1.5 / 13 | 4,164/s (kept) | 92 / 149 | 15.2/s, 256 ms |
| 16 of them | 1.4 / 11 | 14.5/s, 1,090 ms | 3.8 / 118 | 4,538/s (kept) | 380 / 435 | 15.1/s, 1,023 ms |
| 1 recorded 580 KB upload (call 1720) | 1.2 / 4 | 109/s, 9 ms | 6.3 / 115 | 75/s, 12 ms | 5.8 / 27 | 78/s, 12 ms |
| 4 of them | 1.4 / 8 | 366/s, 9 ms | 45 / 172 | 78/s, 52 ms | 46 / 112 | 80/s, 52 ms |
| 16 of them | 3.5 / 26 | 495/s, 32 ms | 149 / 234 | 80/s, 199 ms | 149 / 194 | 80/s, 199 ms |
| 1 recorded 160 KB batch (call 354) | 1.3 / 4 | 53/s, 20 ms | 21.3 / 153 | 39/s, 26 ms | 22.7 / 38 | 40/s, 25 ms |
| 4 of them | 1.1 / 6 | 188/s, 20 ms | 52 / 103 | 40/s, 101 ms | 56 / 109 | 40/s, 100 ms |
| 16 of them | 1.1 / 7 | 192/s, 81 ms | 356 / 394 | 39/s, 409 ms | 351 / 395 | 40/s, 402 ms |

In plain terms: on Rust a 1.2 ms lookup waits at most 26 ms behind anything tried here (16 clients uploading 580 KB
each); on JS it waits 0.45 s behind 16 text searches, 16 large SNOMED CT expansions or 16 batches, and 0.15 s behind
16 uploads. On the 2-CPU Rust it waited up to 1.7 s behind 16 uploads of 28 MB (section 2, item 4).

### Overload: 60 s above capacity, then 20 s of the probe alone

Open loop at a fixed rate (client gives up at 30 s and holds at most 4,096 requests open), a probe every 100 ms
(`scripts/overload.sh`, `scripts/vm.sh`).

| flood | server | 200/s | refused | 200: typical / longest | probe typical / longest, refused | after |
|---|---|---:|---|---|---|---|
| expansions 2,000/s | Rust 4 CPUs | 727 | 76,361 503, all with Retry-After | 79 ms / 0.57 s | 1.2 / 7 ms, 66 of 589 refused | probe 1.3 ms in the next second; RSS 1.28 GB (from 0.6) |
| expansions 2,000/s | JS | 594 | none; 1,083 resets, 1,022 client timeouts, 82,241 not sent (4,096 open) | 5.5 s / 30 s | 338 / 545 ms, none refused | probe 1.4 ms; RSS 1.5 GB |
| cheap 25,000/s | Rust 4 CPUs | 7,216 | 1,067,014 503 | 9.6 ms / 0.17 s | 9.8 / 62 ms, 408 of 581 refused | probe 1.3 ms; fds 2,122 -> 130 within 30 s |
| cheap 25,000/s | JS | 2,856 | none; 6,063 client timeouts | 309 ms / 30 s | 85 / 413 ms, none refused | probe 1.3 ms; RSS 1.57 GB |
| expansions 1,000/s | Rust 2 CPUs, MemoryMax 5.9 GB | 294 | 42,349 503 | 166 ms / 1.1 s | 1.2 / 8 ms, 38 of 590 refused | probe 1.3 ms |
| cheap 15,000/s | Rust 2 CPUs, MemoryMax 5.9 GB | 2,572 | 745,623 503 | 22 ms / 0.32 s | 26 / 100 ms, 378 of 533 refused | probe 2.1 ms |

### Slow and hostile clients (4 CPUs)

`scripts/hostile.py`, `scripts/hostile.sh`; probes every 0.2 s on new connections: GET LOINC `$lookup`, POST UCUM
`$validate-code`.

| clients | Rust | JS |
|---|---|---|
| 80 trickling POST bodies (Content-Length 100,000, 1 byte / 2 s) | 68 dropped with 408 at 10 s, 12 refused 503 at once; every POST probe 503 for those 10 s; GET 1.7 ms | none answered in 37 s; probes 3.1 / 1.6 ms typical, under 20 ms |
| 16 slow readers of a 0.95 MB expansion (4 KB/s) | probes unaffected (worst 4.4 ms); +40 MB anonymous; none cut in 37 s | probes up to 0.69 s; +580 MB anonymous; none cut |
| 1,000 / 5,000 idle keep-alive connections | probes worst 20 ms; +20 / +95 MB; none closed in 37 s (1,000 in 150 s) | probes worst 67 / 82 ms; +33 MB for 5,000; closed after 68 s |
| 1,000 connections that never send | none closed in 150 s | none closed in 150 s |
| 32 LOINC text searches, each closed by the client right after sending | 0.01 CPU s used: the work is dropped | 1.5 CPU s (one search's worth): dropped |
| the same 32, read to the end | 0.2-2.0 s each, 5.6 CPU s | 38.5-39.2 s each, 40 CPU s (no expansion cache hit: each search ran) |
| 16 x 28 MB uploads at once | 9 answered, 7 refused (1-3 as 503, the rest a broken pipe); probes worst 0.14-0.29 s; RSS 3.4 GB peak | 16 answered; probes worst 1.1-2.6 s; RSS 2.3-2.6 GB peak |
| 64 x 4 MB uploads at once | 64 answered; probes worst 0.36 s | 64 answered; probes worst 3.1 s |
| connection per request (16 / 64 clients, cheap) | 6,285 / 5,891 req/s, against 6,925 / 6,429 with keep-alive | 2,277 / 2,355 against 2,943 / 2,986 |

### Sessions (4 CPUs, `scripts/sess.sh`, `scripts/sessions.py`)

Rust's session database on disk, idle limit 120 s; JS `cacheTimeout` 2 minutes (it prunes every 5 minutes).

| step | Rust | JS |
|---|---|---|
| 2,000 sessions, each a 16 KB CodeSystem upload | 5.7 s; RSS 0.59 -> 1.00 GB; database 35 MB | 2.3 s; 0.67 -> 0.84 GB |
| one session, 64 clients validating against its upload, 15 s | 36,284 req/s, typical 1.7 ms, longest 38 ms | 5,932 req/s, typical 9.8 ms, longest 43 ms; RSS +550 MB |
| 3,000 more x 16 KB, then 200 x 386 KB | RSS 1.71 GB; database 126 MB + 5 MB WAL | RSS 1.93 GB |
| 330 s idle: every session past its limit | the first 2,000 answer 404 (as documented); RSS 1.71 GB; WAL 127 MB | 404; RSS 0.75 GB |
| 2,000 new x 16 KB | +30 MB; database and WAL unchanged at 252 MB on disk | +135 MB |

### Start, first calls, languages

`scripts/coldstart.py`, polling a LOINC `$lookup` every 20 ms from launch.

| | first correct answer | memory then |
|---|---|---|
| Rust, package store built before | 1.2 s | 535 MB RSS, 335 MB anonymous |
| Rust, empty package store (builds 117 MB) | 25.2 s | 485 MB |
| JS | 20.2 s | 670 MB |

After the first answer Rust's cheap mix took 21 ms for all 24 calls the first time and 14-15 ms after (longest call
3.2 ms the first time); JS 62 ms then 28-30 ms. First lookup in each of 26 editions: Rust 0.6-9.6 ms (second 0.3-1.0 ms,
5-16 MB of file pages each); JS 1.1-6.5 ms (second 0.9-3.5 ms).

LOINC text search (`filter=blood`, count 10) with `displayLanguage` in each of LOINC 2.83's 21 other languages, in turn:
on Rust the first one (ar-JO) took 326-330 ms and 1 CPU s and added 115-122 MB of resident memory, of which 5-8 MB
anonymous (the rest file pages); each of the other 20 took 0.3-5.8 ms the first time. All 21 together added 31-33 MB of
anonymous memory and 157-244 MB of resident memory. JS: 40 ms for the first, 5-15 ms each for the rest, 7 MB anonymous
in all.

### Ten minutes of the mixed load (`scripts/soak.sh`)

8 cheap clients, 4 expansion clients and 4 replay clients at once for 600 s, then 60 s idle; memory every 2 s.

| server | cheap req/s, typical / longest ms | expand req/s, typical / longest ms | replay req/s, typical / longest ms | anonymous memory at 2 / 4 / 6 / 8 / 10 min, then idle |
|---|---|---|---|---|
| Rust 4 CPUs | 2,337, 2.9 / 140 | 367, 7.0 / 3,388 | 984, 2.9 / 611 | 836 / 941 / 847 / 871 / 919 MB, 848 MB idle: no trend |
| Rust 2 CPUs, 5.9 GB scope | 3,004, 2.4 / 134 | 152, 19.3 / 491 | 664, 2.5 / 489 | 834 / 796 / 773 / 776 / 707 MB: no trend |
| JS | 291, 25.4 / 173 | 183, 17.3 / 257 | 43, 16.4 / 925 (1 in 10 over 0.5 s) | 1,078 / 1,092 / 1,092 / 1,169 / 1,264 MB, 1,221 MB idle: rising about 23 MB a minute over the last 6 minutes |

## 4. Behaviour against DEPLOYMENT.md

| documented | seen |
|---|---|
| `workers`: available logical CPUs, bounded 2-16 | taskset to 4 CPUs gave 4 workers, to 2 gave 2 (the count follows the CPU affinity, `available_parallelism`) |
| "Expansion and batch work can use up to one fewer worker, leaving a slot for lookup and single validation" | held: behind 16 expansions or batches a lookup waited at most 12 ms. On 2 CPUs this means one expansion at a time and half the CPU idle under an expansion load (section 1, item 6). Uploads (a `$validate-code`) are not limited and can take every worker |
| `queue` 64; overload returns `too-costly`, HTTP 503, `Retry-After: 1` | held: every 503 carried `Retry-After: 1`; beyond 68 admitted requests on 4 CPUs every request is refused at once, including the lookups the reserved slot is for |
| "a client sending a body slowly takes no admission slot" | held for admission (GETs unaffected), but such clients take `max_body_reads` slots, and with all 68 taken every POST with a body is refused at once, as `max_body_reads` documents |
| `body_timeout_seconds` 10: a trickled body is dropped with HTTP 408 after about 10 s | held: 68 of 80 got 408 at 10 s |
| `max_body_memory_bytes` 256 MiB: a body that does not fit gets 503 with `Retry-After: 1`; the parsed form is not counted | the limit held (9 x 28 MB admitted); many refused clients saw a closed connection rather than the 503; the parsed form took about 12 times the bytes (3.4 GB RSS for 255 MB of bodies) |
| `timeout_seconds` 30 | no request ran that long here; the JS-side 30 s figures are the load generator's own limit |
| `session_idle_seconds`: an operation on an expired session returns HTTP 404 | held (2,000 of 2,000 at 404 after 330 s with the limit at 120 s) |
| `upload_cache_bytes` 64 MiB; "actual memory also includes decoded facts and postings" | memory after sessions and uploads stayed far above it (1.7 GB after all sessions expired, 4.8 GB after uploads); not separated into cache and allocator retention |
| Cancelling a request affects its own SQLite operations | a request whose client closed the connection used no CPU (32 text searches: 0.01 s against 5.6 s read to the end) |
| (nothing documented) idle connection limits | none seen: idle and silent connections stay open |

## 5. Not covered

- The JS cluster (`node cluster.js`, the JS documentation's recommendation for many clients) was not run; JS figures are
  one process.
- Clients that honour `Retry-After`: the load generator sends again at once.
- R5, CPT (licensed: left out), NDC and ICD-11 (left out of both servers from 09:10, as above, so the per-edition
  first lookups do not include them), HTTP/2, TLS, a proxy in front.
- The JS process's slow growth in the soak was not followed past 10 minutes.
- Why Rust stops at 2.8 of 4 cores, and why its memory stays up after uploads and sessions (allocator retention or
  kept state): measured, not profiled.
- Session counts beyond 7,200, uploads past 28 MB, connection counts past 5,000, and slow readers of more than 16.
- The public VM was not touched; its limits were imitated with taskset and a systemd user scope.

## Scripts and runs

All in `../.agent-scratch/fhirsmith-next/task150/` (`scripts/`, `runs/`, `data/`):
`lg/main.go` (the load generator, built to `bin/lg`), `export_corpus.py`, `mixes.py`, `check.py`, `mkman.py`, `up.sh`,
`down.sh`, `js150.py` (from task147 `js405.py`), `mem.py`, `threadcpu.py`, `scale.sh`, `scale-all.sh`, `hol.sh`,
`overload.sh`, `hostile.py`, `hostile.sh`, `sessions.py`, `sess.sh`, `coldstart.py`, `cold3.sh`, `vm.sh`, `vm2.sh`,
`soak.sh`, `queue.sh`, `queue2.sh`, `queue3.sh`, `tables.py`, `tables2.py`, `holtable.py`. Every server run took
`heavy.lock` for at most one scenario. Nothing was sent off the machine: the JS process ran with the harness's
loopback-only preload, Rust with `hgvs_validation_url` null (its only outgoing call).

## 6. After task 156 (overload and admission)

Measured 2026-11-28 with the task 150 scenarios and pinning (server on CPUs 0-3 or 0,1, load generator on 4, 5, 10, 11),
both binaries in the same session: before `task147/server-g2` (main `851f047`, admission unchanged up to `e481ace`),
after `task156/server-a3` (branch `task156-overload`). The box was shared with other agents; numbers move by about 5 %
between repeats. Scripts and runs: `../.agent-scratch/fhirsmith-next/task156/b/` (`scripts/suite.sh`, `qrun.sh`,
`after.sh`, `t156.py`, `holtable.py`; runs `q-`, `over-`, `host-`, `hol-`, `soak-` `before`/`after`).

What changed:

- A pool of worker threads (`src/http/pool.rs`) replaces the four admission semaphores and `spawn_blocking`. Each
  thread runs one request after another with no hand-over between the I/O and blocking threads; this, not the
  locks or SQLite, was the ceiling (4 workers on 4 CPUs: 2.85 cores before, 3.77 after with the same 4 workers; the
  old code with 8 workers reached 3.5). `workers` now defaults to the CPUs plus one, and costly work (expansion,
  batch, supplied value sets, any body of 32 KiB or more, its parsing included) may use one fewer, so it keeps every
  CPU busy and a lookup still has a thread. A free thread takes the oldest request it may run.
- `queue` defaults to 4,096 (costly requests at most one in 16 of these places, 256); the class is decided before
  the body is parsed and the 503 body is written once, so a refusal costs little; a request whose client left
  leaves the queue at once. Chosen over cost-weighted or sojourn-time admission because the plain long queue
  removed every refusal in the closed-loop runs and in the cheap flood (the load generator holds at most 4,096
  open), and the per-class bound keeps costly waits bounded; nothing adaptive was needed.
- `max_body_reads` is removed: a body holds only the bytes that have arrived, under `max_body_memory_bytes`.
- The server serves HTTP/1.1 itself (`src/http/serve.rs`): `connection_idle_seconds` (60) closes a connection that
  sends no request head for that long after opening or after its last response; a body the handler did not read to
  its end (a refusal) is read and discarded within `max_request_bytes` and the body timeouts, so the client reads
  the 503.

### Many clients (closed loop, 15 s per level)

req/s counts 200 answers; cores is the server's CPU use.

| CPUs | mix, clients | before req/s (cores) | before typical / longest ms | after req/s (cores) | after typical / longest ms |
|---|---|---:|---|---:|---|
| 4 | cheap 16 | 8,073 (2.8) | 1.9 / 16 | 11,262 (3.7) | 1.3 / 18 |
| 4 | cheap 64 | 8,024 (2.8) | 7.9 / 27 | 11,183 (3.7) | 5.6 / 23 |
| 4 | cheap 128 | 5,498 (3.2), plus 74,519/s 503 | 12.8 / 119 | 11,886 (3.8), no 503 | 10.7 / 25 |
| 4 | expand 16 | 799 (2.9) | 16.3 / 272 | 1,250 (3.9) | 10.0 / 352 |
| 4 | expand 64 | 797 (2.8) | 72.6 / 465 | 1,196 (3.9) | 46.7 / 440 |
| 4 | expand 128 | 516 (3.5), plus 61,076/s 503 | 117.5 / 522 | 1,253 (3.9), no 503 | 92.2 / 481 |
| 4 | replay 16 | 10,372 (3.0) | 1.0 / 62 | 14,310 (3.5) | 0.8 / 48 |
| 4 | replay 64 | 10,051 (3.0) | 1.2 / 115 | 14,893 (3.7) | 3.9 / 53 |
| 4 | replay 128 | 5,431 (3.2), plus 55,967/s 503 | 1.9 / 114 | 15,683 (3.7), no 503 | 7.6 / 69 |
| 2 | cheap 16 | 5,428 (1.6) | 2.9 / 17 | 7,053 (1.9) | 2.1 / 16 |
| 2 | cheap 64 | 5,386 (1.6) | 11.8 / 25 | 7,158 (1.9) | 8.9 / 25 |
| 2 | cheap 128 | 3,559 (1.7), plus 55,172/s 503 | 19.6 / 82 | 7,152 (1.9), no 503 | 17.8 / 34 |
| 2 | expand 16 | 281 (1.0) | 41.8 / 293 | 694 (2.0) | 17.6 / 299 |
| 2 | expand 64 | 270 (1.0) | 192.4 / 713 | 701 (2.0) | 73.9 / 485 |
| 2 | expand 128 | 166 (1.8), plus 47,379/s 503 | 325.6 / 1,081 | 656 (2.0), no 503 | 174.3 / 574 |
| 2 | replay 16 | 5,460 (1.4) | 0.5 / 67 | 8,948 (1.9) | 1.0 / 52 |
| 2 | replay 64 | 6,125 (1.5) | 0.5 / 276 | 9,013 (1.9) | 4.5 / 86 |
| 2 | replay 128 | 2,316 (1.7), plus 57,436/s 503 | 1.7 / 140 | 8,946 (1.9), no 503 | 8.4 / 189 |

Per core used, cheap calls: before 2,850 a second, after 3,020 (11,183 on 3.7 cores; JS 2,900). A perf profile of
the 64-client cheap flood after the change (`runs/q-perf-a3`) puts 94 % of user time on the worker threads and 6 % on
the HTTP threads; by library, SQLite 19 %, libc 36 % (malloc, free, memcpy, mutexes) and the server 40 %, whose top
entries are `serde_json::Value` / IndexMap building, hashing and serialising; nothing in the HTTP or admission path is worth taking further (the request id, CORS
headers and query parsing do not show). The remaining cost per lookup is in building answers as `Value` trees.

### Overload: 60 s open loop above capacity, probe every 100 ms

| CPUs | flood | before: 200/s, 503s, probe typical / longest, probe refused | after: 200/s, 503s, probe typical / longest, probe refused |
|---|---|---|---|
| 4 | cheap 25,000/s | 7,366/s, 1,058,020 503, 9.8 / 17 ms, 391 of 579 refused | 11,826/s, none refused (the load generator's 4,096 open requests all wait), 345 / 385 ms, 0 of 136 refused |
| 4 | expansions 2,000/s | 781/s, 73,158 503, 1.1 / 6 ms, 83 of 591 refused | 1,185/s, 48,921 503 (costly places full), 0.9 / 7 ms, 0 of 591 refused |
| 2 | cheap 15,000/s | 4,772/s, 613,693 503, 14.1 / 19 ms, 397 of 574 refused | 7,143/s, none refused, 577 / 600 ms, 0 of 91 refused |
| 2 | expansions 1,000/s | 316/s, 41,037 503, 1.1 / 6 ms, 40 of 591 refused | 680/s, 19,210 503, 0.8 / 4 ms, 0 of 592 refused |

In plain terms: under a cheap flood three times capacity a lookup is no longer refused; it waits its turn behind
the 4,096 requests ahead of it, 0.35 s on 4 CPUs and 0.58 s on 2 (JS: 85 ms typical, 413 ms at worst). Under an
expansion flood the excess expansions are still refused, and a lookup is answered in about 1 ms.

### Hostile clients

| scenario | before | after |
|---|---|---|
| 80 trickling POST bodies, 4 CPUs | 68 dropped with 408 at 10 s, 12 refused 503; 50 of 50 POST probes 503 in those 10 s | all 80 dropped with 408 at 10 s; 223 of 223 POST probes 200, 0.74 ms typical, 2.6 ms at worst |
| 16 x 28 MB uploads at once, 4 CPUs | 8 answered, 4 read the 503, 4 broken pipe; probe worst 257 ms; RSS peak 2.9 GB | 7 answered, 9 read the 503, no broken pipe; probe worst 63 ms; RSS peak 2.5 GB |
| 16 x 28 MB uploads at once, 2 CPUs | 9 answered, 2 read the 503, 5 broken pipe; a 1.7 ms lookup waited up to 862 ms | 9 answered, 7 read the 503, no broken pipe; lookup worst 5.7 ms |
| 64 x 4 MB uploads, 4 / 2 CPUs | 64 answered; lookup worst 495 / 950 ms | 64 answered; lookup worst 7 / 11 ms |
| 1,000 idle keep-alive connections, 4 CPUs | none closed in 90 s | all closed at 61.5 s |
| 1,000 connections that never send, 4 CPUs | none closed in 90 s | all closed at 61.5 s |

(Uploads now count as costly and are parsed on the worker that runs them, at most `workers - 1` at once; before,
each was parsed on a thread of its own as soon as its body was in. Memory after the waves is not higher: RSS
after 16 x 28 MB then 64 x 4 MB, before 2.7 / 3.5 GB, after 2.4 / 3.3 GB on 4 CPUs; 2.8 / 3.5 against 1.9 / 2.3 GB
on 2. The 12-times parsed size is task 157's.)

### What a lookup waits behind slow requests

The LOINC `$lookup` probe (1.2 ms alone) every 50 ms behind K clients sending a slow call back to back
(`scripts/hol.sh`), longest wait in ms, and the slow call's rate:

| behind | 4 CPUs before: lookup longest, background req/s | 4 CPUs after | 2 CPUs before | 2 CPUs after |
|---|---|---|---|---|
| 16 LOINC text searches | 6 ms, 15.6/s | 5 ms, 17.4/s | 3 ms, 5.8/s | 4 ms, 11.7/s |
| 16 SNOMED CT is-a count 10,000 | 7 ms, 63/s | 4 ms, 90/s | 4 ms, 19/s | 4 ms, 47/s |
| 16 condition-code count 200 | 14 ms, 15.4/s | 5 ms, 18.0/s | 10 ms, 5.8/s | 4 ms, 10.4/s |
| 16 uploads of 580 KB (call 1720) | 21 ms, 488/s | 6 ms, 597/s | 20 ms, 268/s | 4 ms, 312/s |
| 16 batches of 160 KB (call 354) | 10 ms, 180/s | 7 ms, 318/s | 4 ms, 52/s | 4 ms, 167/s |

Full tables (1, 4 and 16 clients): `scripts/holtable.py before4 after4` and `before2 after2`. The property task 150
found (a lookup waits at most a few ms behind anything) holds, and on 2 CPUs the slow calls now run two at a time.

### The 3.4 s expansion of the soak

Not reproduced. Five minutes of the same mixed load on 4 CPUs with every expansion logged: before, the longest of
134,023 took 341 ms; after, the longest of 195,885 took 503 ms; both the condition-code expansion with count 200
(163 ms alone), its time stretched by the other 15 clients. The 3.4 s of task 150 is not explained.

## 7. After task 157 (memory of uploads)

Branch `task157-upload-memory`; scripts and runs in `../.agent-scratch/fhirsmith-next/task157` (`s149/`, `bin/`,
`t150/`, `results-*.ndjson`, `logs/`). All runs Rust only on loopback, one server (or one pair) at a time.

**Where an upload's memory went** (counting allocator, `tests/upload_memory.rs`, each allocation as glibc lays it
out; a 10.6 MB code system of 200,000 concepts with a code and a display each, as task 149's uploads):

| held, times the JSON text | before | after |
|---|---|---|
| the concept tree (`serde_json::Value`: an `IndexMap` of 112-byte entries and a hash table per concept, every key and string its own allocation) | 9.2 | none kept (each node as its compact JSON text: 1.0) |
| codes in order, code -> ordinal map, code -> position map (a second and third copy of every code) | 3.4 | 1.5 (one copy; the maps are a table of `u32` ordinals; a case-sensitive system's positions are its ordinals) |
| facts, once a request reads every concept | 14.3, kept | up to 8 MiB kept, made again from the text |
| name index, once a request searches text | 6.2 | 7.2 (unchanged in kind; the build parses the node texts) |
| an upload read once by `$validate-code` | 13.4 (230 MB for 17 MB) | 2.5 (44 MB for 17 MB) |

A code system with a hierarchy, a designation, a property and an extension per concept holds 2.9 times its text
(before about 13). A value set of 100,000 listed codes holds 1.0 times its text (before 9.4): a compose that takes 4 MiB
or more as a tree is kept as text, as an installed value set's is, and parsed while a request reads it (the parsed
composes kept are bounded apart, 16 MiB of their text with the installed ones'). `Indexed::held_bytes` estimates
these within 1% for the three shapes measured, and the upload index store now counts that, recounted as indexes are
used, instead of input text; its default is 256 MiB (it was 64 MiB of text, about 1 GB held).

**Plateaus** (`bin/mm.sh`: 16 distinct 17 MB uploads, then 4 whole-system validations of 5.6 MB uploads and 4
CodeableConcepts of 1,000 codings; MB):

| | after 4 | after 16 | after the rest | 13 s idle (RssAnon) |
|---|---|---|---|---|
| main, glibc | 1,361 | 1,501-1,850 | 1,947 | 2,003 (1,574) |
| new, glibc | 1,323 | 1,333 | 1,479 | 965 (538) |
| new, jemalloc (LD_PRELOAD) | 865 | 993 | 984 | 1,123 (695) |
| new, tcmalloc_minimal (LD_PRELOAD) | 860 | 817 | 998 | 1,119 (690) |
| main, jemalloc | 1,107 | 1,788 | 1,714 | 1,738 (1,307) |

**Sessions** (`t150/scripts/sess.sh`, as task 150: 2,000 + 3,000 sessions with 16 KB uploads, 200 with 386 KB, 330 s
idle until they expire, 2,000 more; RSS / anon MB): main 1,525 peak, 1,523 / 1,275 after expiry and after 2,000 more;
new 868 peak, 860 / 613; new with jemalloc 785 peak, 647 / 411 after expiry, 679 / 443 after 2,000 more. Expired
sessions free nothing of their own (their bodies are in SQLite); what stays is the upload index store (bounded) and
what the allocator keeps.

**Allocators** (bench pairs on 180 requests of task 149's upload, validation, batch and lookup sets, the same new
binary on both sides): tcmalloc_minimal sum of minima 6,165 -> 5,228 ms, median request 0.88 of glibc, none slower;
jemalloc 6,139 -> 6,040 ms, median 0.88, four slower (`cs300000-vc-first` 308 -> 356 ms, three of 1-5 ms by 2-3 ms).
mimalloc is not installed and no crate could be fetched (loopback only); not measured. Not switched.

**Time** (bench pairs, new against main, minima; 406 requests of task 149, then subsets): answers equal on all but the
metadata port and a session id. A 17 MB upload's `$validate-code` 357-367 -> 310 ms (first) and 359-372 -> 308-322
(repeat); 28 MB 617-690 -> 522-582; `cs100000-vv-whole-first` 110 -> 70; `cs100000-lookup-repeat` 112 -> 70;
`props1000-vc-lang-first` 131-148 -> 31; `sess-vc-100k-resent` 13.5-14.8 -> 7.9-9.2 and `cs10000-vv-whole-first`
9.9-10.2 -> 7.3-7.8 (the body's depth is now bounded by the scan that finds its uploads: `json_deep::too_deep` was 6-7%
of the profile, 0.7-0.8 ms per MB); `tr-inline-50000-last` 110-120 -> 112-113 (the scan was 3 of the 16 ms task 155
added; the rest is not the scan). Slower: a whole-system read of all facts of a kept 300,000-concept upload pays the
facts again each time (0.5 s; before, 32 ms once they were kept); the first text search of it 612 -> 741 ms; a fresh
upload of 3,000 concepts with many properties (`props3000-lookup-first`) 100 -> 113 ms alone (writing the node texts);
`listed-up100000` (a 100,000-concept upload and a value set listing its codes) 147 -> 189 ms in the pairs but
126 -> 112 alone: between its rounds the pairs send uploads of 17 and 28 MB, which the store now counts at what they
hold (45-75 MB each) and which then push the 14 MB index of this one out of the 256 MiB store, where main counted them
at their text (inferred from the two runs, not traced). A value set compose kept as text from 256 KiB of tree made
`vcvs/listed-10000-present` 4.1 -> 6.1 ms in the pairs (parsed again each time); from 4 MiB (about 15,000 codes),
with the large definitions kept by last use, it is 4.2 -> 4.4. `lk-sct-protein-children` (no upload) 14-15 -> 18-20 ms in
two pairs, 15.0 -> 15.1 in a third: noise.
