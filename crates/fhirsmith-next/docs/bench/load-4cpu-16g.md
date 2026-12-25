# Rust and the JS sqlite-v2 engine, each in 4 CPUs and 16 GiB

Measured on the 6-core / 12-thread, 62 GiB development box, loopback only, one server at a time.

- **Rust main**: `09e43a7` (the code of main `e1703c5`; binary `task147/server-c178`, sha256 `dbafa1ec…`), measured
  2026-12-01 (task 179).
- **Rust before the round**: `b3f1a2c` (`task147/server-c170`, sha256 `5e3ebf73…`), the binary before tasks 172-178,
  measured 2026-11-29 (task 171). Same scripts, same data, same box.
- **JS single**: FHIRsmith `5ae37b26` (`task160/js`; its `tx/sqlite-v2` is the engine of PR #405), `node
  --max-old-space-size=8192 server.js`, Node 24.
- **JS cluster**: the same checkout, `node --max-old-space-size=8192 cluster.js` (every process gets the 8 GB heap limit). It
  chose its default for 4 CPUs: a master, which also serves, and 2 workers.

The JS figures are from 2026-11-29 (task 171); JS has not changed since. As a check that the box measures the same,
the single-process scaling run was repeated on 2026-12-01: every cell within 3% of its 11-29 requests per second
(cheap at 64 connections 3,025 -> 3,110/s, expand 381 -> 384, replay 1,554 -> 1,553). The cluster and the Health
Samurai runs of JS were not repeated.

Each server ran in a systemd scope with `MemoryMax=16G`, no swap, `CPUQuota=400%`, pinned to CPUs 0-3 (four physical
cores). The load generator ran on CPUs 4, 5, 10, 11. "Cores" is the scope's CPU time over wall time; memory is the
scope's (process memory plus the file cache charged to it). Answer reuse was at its default (on) in every run, as in
task 171. Scripts: `benchmarks/task171/scripts/`; task 179's tabulation and numbers: `benchmarks/task179/`.

Not as deployed: the cluster documentation puts nginx in front; here the clients connect to the cluster's port
directly. Nothing here ran against a public server.

## Summary

- Saturated (64-256 connections), Rust main answers 24,200 cheap calls a second against 13,600 before the round,
  1,850 expansions against 1,450, and 19,800-20,200 replay calls against 14,300-15,400. Against JS that is 3.6x the
  cluster and 8x one process on cheap calls, 2.4-2.7x and 4-5x on expansions, 5-6x and 13x on the replay.
- With one connection Rust main answers cheap calls in 0.35 ms (median) against 0.41 before and 0.38 for one JS
  process: level with JS, as before.
- At 256 connections a replay call waits 12 ms (median) on Rust main, 17 ms before the round, 13.5 ms on the cluster
  and 92 ms on one JS process; the slowest 1% wait up to 23 ms on Rust main, 33 ms before, 0.54 s on the cluster and
  3.3 s on one process.
- Health Samurai benchmark at 50 users: Rust main is level with or faster than before on every test; the largest gains are EX08
  (SNOMED CT is-a + attribute + text filter, 3,058 -> 5,948/s) and EX04 (large VSAC value sets with text filters,
  294 -> 458/s, where Rust and the JS cluster were level before; the cluster does 276/s).
- Memory: idle 262 MiB on the scaling data (388 before); the Health Samurai run peaked 211 MiB higher than before
  (1,517 against 1,306 MiB) but held 376 MiB of process memory at the end against 1,133.

- Task 180 (branch `task180-arenas`; section 4): with 1-4 connections faster (expansions at one connection 351
  -> 504/s, HS EX04 at one user 70-74 -> 106-109/s, EX08 714 -> 990-1,012/s), from 16 connections level (within
  4%); under load the scope holds the memory it freed until a minute without requests (1.2-1.3 GiB at the end of
  the scaling floods against 0.4-0.6, 1.9-2.0 GiB after the HS tests against 0.4), the same as main 70 s later.

## 1. Scaling: 1 to 256 connections (`scale.sh`)

Task 150's mixes on the replay manifest without CPT (`docs/bench/adversarial-load.md`): **cheap** (lookups and
validations), **expand** (182 expansions), **replay** (the recorded R4 corpus, 3,534 calls in order). Closed loop,
20 s per cell after 2 s warm-up, keep-alive connections. No request on any server got a 5xx, a 429 or a timeout.
Each cell: requests per second with status 200, median ms / 99th-percentile ms, cores.

**cheap**

| Connections | Rust main | Rust before the round | JS single | JS cluster |
|---:|---|---|---|---|
| 1 | 2,623/s, 0.4 / 0.7 ms, 0.8 | 2,174/s, 0.4 / 0.9 ms, 0.8 | 2,227/s, 0.4 / 0.8 ms, 1.0 | 1,065/s, 0.9 / 1.7 ms, 1.1 |
| 4 | 12,195/s, 0.3 / 0.8 ms, 2.3 | 8,976/s, 0.4 / 1.2 ms, 2.4 | 2,925/s, 1.3 / 4.2 ms, 1.1 | 3,565/s, 1.0 / 3.4 ms, 2.4 |
| 16 | 22,199/s, 0.7 / 1.9 ms, 3.6 | 14,289/s, 1.1 / 2.5 ms, 3.6 | 3,049/s, 5.0 / 9.0 ms, 1.1 | 5,866/s, 2.4 / 7.2 ms, 3.2 |
| 64 | 24,202/s, 2.6 / 5.4 ms, 3.8 | 13,586/s, 4.7 / 6.9 ms, 3.7 | 3,025/s, 20.6 / 26.7 ms, 1.1 | 6,495/s, 9.1 / 20.3 ms, 3.6 |
| 256 | 24,226/s, 10.5 / 15.1 ms, 3.8 | 13,646/s, 18.7 / 21.9 ms, 3.7 | 2,935/s, 86.3 / 99.8 ms, 1.1 | 6,703/s, 37.3 / 56.7 ms, 3.7 |

**expand**

| Connections | Rust main | Rust before the round | JS single | JS cluster |
|---:|---|---|---|---|
| 1 | 355/s, 0.6 / 20.3 ms, 1.0 | 359/s, 0.6 / 22.5 ms, 0.9 | 229/s, 0.9 / 47.5 ms, 1.1 | 164/s, 1.6 / 54.0 ms, 1.2 |
| 4 | 1,443/s, 1.0 / 19.3 ms, 3.2 | 1,175/s, 1.1 / 23.3 ms, 3.2 | 239/s, 13.3 / 80.2 ms, 1.1 | 572/s, 2.8 / 55.3 ms, 3.0 |
| 16 | 1,860/s, 6.8 / 29.4 ms, 3.9 | 1,485/s, 8.6 / 34.4 ms, 3.9 | 242/s, 57.4 / 199.1 ms, 1.1 | 589/s, 22.0 / 120.7 ms, 3.2 |
| 64 | 1,852/s, 31.5 / 98.7 ms, 3.9 | 1,454/s, 39.6 / 114.0 ms, 3.9 | 381/s, 141.5 / 377.3 ms, 1.1 | 687/s, 84.5 / 246.0 ms, 3.2 |
| 256 | 1,780/s, 135.5 / 261.1 ms, 3.9 | 1,366/s, 178.7 / 364.4 ms, 3.9 | 461/s, 215.5 / 538.7 ms, 1.1 | 728/s, 348.2 / 503.8 ms, 3.2 |

**replay**

| Connections | Rust main | Rust before the round | JS single | JS cluster |
|---:|---|---|---|---|
| 1 | 2,643/s, 0.2 / 4.3 ms, 0.8 | 2,389/s, 0.2 / 4.8 ms, 0.8 | 1,122/s, 0.3 / 11.0 ms, 1.1 | 719/s, 0.6 / 13.7 ms, 1.2 |
| 4 | 11,540/s, 0.2 / 3.6 ms, 2.3 | 9,998/s, 0.2 / 4.4 ms, 2.5 | 1,342/s, 0.6 / 37.0 ms, 1.2 | 2,041/s, 0.7 / 20.2 ms, 2.7 |
| 16 | 18,905/s, 0.6 / 4.5 ms, 3.4 | 14,891/s, 0.8 / 5.7 ms, 3.4 | 1,535/s, 2.3 / 160.6 ms, 1.2 | 2,974/s, 1.8 / 52.9 ms, 3.4 |
| 64 | 20,246/s, 2.8 / 8.0 ms, 3.7 | 15,355/s, 3.7 / 10.2 ms, 3.6 | 1,554/s, 20.9 / 815.6 ms, 1.1 | 3,477/s, 7.8 / 207.4 ms, 3.4 |
| 256 | 19,803/s, 12.2 / 23.3 ms, 3.7 | 14,309/s, 16.8 / 33.0 ms, 3.6 | 1,473/s, 91.3 / 3333.5 ms, 1.1 | 3,761/s, 13.5 / 539.1 ms, 3.4 |

| | Rust main | Rust before the round | JS single | JS cluster |
|---|---|---|---|---|
| Memory idle / peak (MiB) | 262 / 802 | 388 / 844 | 2,142 / 3,268 | 2,258 / 4,966 |
| of the peak, process memory at the end | 411 | 511 | 1,312 | 3,450 |

- Cheap calls: Rust main gains most at 4-256 connections (8,976 -> 12,195/s at 4, 13,586 -> 24,202/s at 64) with the
  same cores (3.7-3.8). Task 172 measured the same step from the allocator change (jemalloc in place of glibc) and
  SQLite's memory counting turned off (`docs/bench/task172-alloc-readers.md`); that this run's gain is mostly those
  two is inferred from that report, not separated here.
- Expansions: 1,454 -> 1,852/s at 64 connections; a single connection is unchanged (359 -> 355/s), so the gain is
  under contention (allocator), not in the single expansion.
- Replay: 15,355 -> 20,246/s at 64 connections.
- One JS process never uses more than 1.2 cores; Rust and the cluster use 3.2-3.9.
- Start to first answer is in section 3; the 4.8 s of task 171's scaling run included building part of the package
  store, so the scaling runs' start times are not comparable.

## 2. Health Samurai tx-benchmark (`hs.sh`)

The benchmark's own k6 scripts, unmodified (`HealthSamurai/tx-benchmark` `78bdffa`; k6 1.6.1): preflight, warm-up
(10 users, 5 s), then every test at 1, 10 and 50 users for 30 s. Data: SNOMED CT International 20260701, US 20260901,
UK 20261021, LOINC 2.82, RxNorm 03022026, THO 7.5.0, US Core 6.1.0, VSAC 0.24.0, IPS 2.0.0, PHIN VADS 0.12.0. These are
the editions installed here, not the benchmark's published data set, so the numbers are not comparable with its
published table. All 20 tests pass preflight on Rust main, as on all three servers before.

Each cell: requests per second, median ms / 95th-percentile ms.
**1 user**

| Test | Rust main | Rust before the round | JS single | JS cluster | Cores (Rust main / before / single / cluster) |
|---|---|---|---|---|---|
| FS01 | 578/s, 0.3 / 4.9 ms | 515/s, 0.3 / 6.4 ms | 98/s, 3.1 / 63.3 ms | 104/s, 3.3 / 60.5 ms | 0.6 / 0.6 / 0.9 / 1.0 |
| LK01 | 1,598/s, 0.4 / 0.5 ms | 1,327/s, 0.5 / 0.8 ms | 1,232/s, 0.5 / 0.8 ms | 823/s, 0.9 / 1.4 ms | 0.5 / 0.5 / 0.7 / 0.9 |
| LK02 | 1,325/s, 0.4 / 0.5 ms | 1,078/s, 0.6 / 0.7 ms | 928/s, 0.8 / 0.9 ms | 709/s, 1.1 / 1.4 ms | 0.4 / 0.5 / 0.7 / 0.8 |
| LK03 | 2,941/s, 0.2 / 0.2 ms | 2,681/s, 0.2 / 0.3 ms | 1,851/s, 0.4 / 0.5 ms | 1,309/s, 0.6 / 0.7 ms | 0.3 / 0.3 / 0.6 / 0.8 |
| LK04 | 2,339/s, 0.3 / 0.3 ms | 2,054/s, 0.3 / 0.4 ms | 1,616/s, 0.4 / 0.5 ms | 1,106/s, 0.7 / 0.9 ms | 0.4 / 0.4 / 0.6 / 0.8 |
| LK05 | 3,319/s, 0.2 / 0.2 ms | 3,174/s, 0.2 / 0.2 ms | 2,202/s, 0.3 / 0.4 ms | 1,280/s, 0.7 / 0.8 ms | 0.3 / 0.4 / 0.6 / 0.9 |
| VC01 | 2,410/s, 0.3 / 0.3 ms | 2,143/s, 0.3 / 0.4 ms | 1,902/s, 0.3 / 0.5 ms | 1,047/s, 0.8 / 1.0 ms | 0.5 / 0.5 / 0.7 / 0.9 |
| VC02 | 2,286/s, 0.3 / 0.4 ms | 2,066/s, 0.3 / 0.4 ms | 1,793/s, 0.4 / 0.5 ms | 1,052/s, 0.8 / 1.0 ms | 0.5 / 0.5 / 0.7 / 0.9 |
| VC03 | 2,268/s, 0.3 / 0.4 ms | 1,971/s, 0.4 / 0.4 ms | 1,650/s, 0.4 / 0.5 ms | 962/s, 0.9 / 1.1 ms | 0.5 / 0.5 / 0.7 / 0.9 |
| EX01 | 495/s, 1.0 / 2.1 ms | 441/s, 1.2 / 2.3 ms | 165/s, 4.5 / 10.1 ms | 112/s, 7.1 / 16.8 ms | 0.5 / 0.5 / 1.0 / 1.0 |
| EX02 | 1,328/s, 0.3 / 0.9 ms | 1,232/s, 0.4 / 1.0 ms | 694/s, 0.6 / 2.3 ms | 408/s, 1.4 / 4.5 ms | 0.4 / 0.5 / 0.8 / 1.0 |
| EX03 | 416/s, 1.6 / 7.0 ms | 366/s, 1.6 / 7.0 ms | 107/s, 6.6 / 26.7 ms | 79/s, 8.5 / 39.9 ms | 0.8 / 0.8 / 1.1 / 1.1 |
| EX04 | 88/s, 7.7 / 27.5 ms | 62/s, 9.4 / 49.6 ms | 7/s, 75.3 / 651.2 ms | 4/s, 101.8 / 783.3 ms | 0.9 / 0.9 / 1.1 / 1.3 |
| EX05 | 1,435/s, 0.3 / 0.6 ms | 1,331/s, 0.4 / 0.7 ms | 777/s, 0.6 / 1.7 ms | 483/s, 1.3 / 2.9 ms | 0.4 / 0.4 / 0.7 / 0.9 |
| EX06 | 633/s, 0.5 / 2.1 ms | 601/s, 0.5 / 2.3 ms | 387/s, 0.8 / 7.6 ms | 261/s, 1.7 / 8.7 ms | 0.6 / 0.6 / 1.0 / 1.0 |
| EX07 | 268/s, 2.7 / 6.4 ms | 276/s, 2.4 / 6.5 ms | 88/s, 8.0 / 22.9 ms | 64/s, 11.9 / 32.4 ms | 0.8 / 0.8 / 1.1 / 1.1 |
| EX08 | 716/s, 0.9 / 2.4 ms | 451/s, 1.2 / 7.1 ms | 99/s, 4.2 / 44.5 ms | 79/s, 6.0 / 51.8 ms | 0.8 / 0.8 / 1.0 / 1.1 |
| SS01 | 3,084/s, 0.2 / 0.2 ms | 3,004/s, 0.2 / 0.2 ms | 2,084/s, 0.3 / 0.4 ms | 1,205/s, 0.7 / 0.8 ms | 0.3 / 0.3 / 0.7 / 0.9 |
| CM01 | 2,606/s, 0.2 / 0.3 ms | 2,487/s, 0.2 / 0.3 ms | 1,393/s, 0.5 / 0.6 ms | 722/s, 1.2 / 1.5 ms | 0.3 / 0.4 / 0.8 / 1.0 |
| CM02 | 2,631/s, 0.2 / 0.3 ms | 2,579/s, 0.2 / 0.3 ms | 1,783/s, 0.4 / 0.5 ms | 956/s, 0.9 / 1.1 ms | 0.3 / 0.3 / 0.8 / 0.9 |

**10 users**

| Test | Rust main | Rust before the round | JS single | JS cluster | Cores (Rust main / before / single / cluster) |
|---|---|---|---|---|---|
| FS01 | 3,802/s, 0.9 / 5.7 ms | 3,408/s, 1.1 / 7.2 ms | 178/s, 24.1 / 166.3 ms | 434/s, 8.7 / 83.2 ms | 2.7 / 3.1 / 1.3 / 3.2 |
| LK01 | 13,237/s, 0.4 / 1.2 ms | 11,025/s, 0.6 / 1.5 ms | 3,049/s, 2.8 / 5.2 ms | 4,551/s, 1.7 / 4.1 ms | 2.5 / 3.0 / 1.1 / 2.8 |
| LK02 | 10,445/s, 0.5 / 1.5 ms | 8,959/s, 0.7 / 1.7 ms | 2,510/s, 3.5 / 6.1 ms | 4,073/s, 1.9 / 4.1 ms | 2.4 / 3.0 / 1.1 / 2.7 |
| LK03 | 22,004/s, 0.3 / 0.7 ms | 21,761/s, 0.3 / 0.7 ms | 5,953/s, 1.4 / 1.8 ms | 7,457/s, 1.1 / 2.3 ms | 1.5 / 1.7 / 1.1 / 2.6 |
| LK04 | 18,984/s, 0.3 / 0.8 ms | 17,493/s, 0.4 / 0.9 ms | 4,448/s, 2.0 / 2.3 ms | 6,385/s, 1.2 / 2.8 ms | 2.1 / 2.4 / 1.1 / 2.7 |
| LK05 | 26,852/s, 0.3 / 0.6 ms | 26,098/s, 0.3 / 0.6 ms | 5,276/s, 1.7 / 2.0 ms | 6,974/s, 1.1 / 2.5 ms | 1.8 / 2.0 / 1.1 / 2.7 |
| VC01 | 22,507/s, 0.3 / 0.7 ms | 20,569/s, 0.3 / 0.7 ms | 3,851/s, 2.2 / 3.0 ms | 6,146/s, 1.2 / 3.0 ms | 2.6 / 2.9 / 1.1 / 2.9 |
| VC02 | 21,322/s, 0.3 / 0.7 ms | 19,652/s, 0.3 / 0.8 ms | 3,715/s, 2.3 / 3.1 ms | 6,023/s, 1.2 / 3.1 ms | 2.6 / 2.9 / 1.1 / 2.9 |
| VC03 | 21,565/s, 0.3 / 0.7 ms | 18,356/s, 0.4 / 0.8 ms | 3,046/s, 2.9 / 3.9 ms | 4,950/s, 1.6 / 3.7 ms | 2.9 / 3.0 / 1.1 / 2.8 |
| EX01 | 3,084/s, 1.6 / 5.9 ms | 2,991/s, 1.7 / 6.1 ms | 197/s, 48.9 / 68.1 ms | 482/s, 18.6 / 33.8 ms | 2.0 / 2.1 / 1.1 / 3.2 |
| EX02 | 10,589/s, 0.5 / 1.6 ms | 10,048/s, 0.5 / 1.8 ms | 1,001/s, 6.5 / 23.1 ms | 2,313/s, 2.4 / 13.4 ms | 2.3 / 2.3 / 1.1 / 3.2 |
| EX03 | 2,851/s, 2.8 / 7.1 ms | 2,356/s, 3.3 / 8.4 ms | 112/s, 76.0 / 167.3 ms | 299/s, 24.7 / 89.4 ms | 3.9 / 3.9 / 1.1 / 3.2 |
| EX04 | 458/s, 20.5 / 36.1 ms | 296/s, 29.1 / 68.4 ms | 56/s, 105.3 / 500.3 ms | 45/s, 109.7 / 682.6 ms | 4.0 / 4.0 / 1.1 / 3.2 |
| EX05 | 11,446/s, 0.5 / 1.3 ms | 11,007/s, 0.5 / 1.4 ms | 1,145/s, 6.2 / 18.3 ms | 2,661/s, 2.5 / 10.4 ms | 2.2 / 2.3 / 1.2 / 3.3 |
| EX06 | 5,521/s, 1.0 / 3.3 ms | 4,756/s, 1.2 / 3.9 ms | 530/s, 15.1 / 42.3 ms | 1,356/s, 4.3 / 21.7 ms | 2.9 / 3.1 / 1.2 / 3.3 |
| EX07 | 2,098/s, 4.0 / 6.9 ms | 1,768/s, 4.8 / 8.3 ms | 99/s, 95.2 / 176.6 ms | 257/s, 32.6 / 79.1 ms | 3.9 / 3.9 / 1.2 / 3.2 |
| EX08 | 5,751/s, 1.3 / 2.8 ms | 2,944/s, 2.6 / 6.8 ms | 128/s, 61.0 / 168.9 ms | 290/s, 24.0 / 97.5 ms | 3.7 / 3.9 / 1.1 / 3.1 |
| SS01 | 25,481/s, 0.3 / 0.6 ms | 24,972/s, 0.3 / 0.6 ms | 5,241/s, 1.6 / 2.2 ms | 6,892/s, 1.1 / 2.5 ms | 1.8 / 1.9 / 1.2 / 2.7 |
| CM01 | 21,840/s, 0.3 / 0.7 ms | 21,401/s, 0.3 / 0.7 ms | 2,361/s, 3.8 / 6.6 ms | 3,813/s, 2.2 / 4.6 ms | 1.8 / 2.0 / 1.1 / 2.8 |
| CM02 | 21,715/s, 0.3 / 0.7 ms | 21,029/s, 0.3 / 0.7 ms | 3,467/s, 2.5 / 4.5 ms | 5,179/s, 1.4 / 3.9 ms | 1.8 / 1.9 / 1.2 / 3.0 |

**50 users**

| Test | Rust main | Rust before the round | JS single | JS cluster | Cores (Rust main / before / single / cluster) |
|---|---|---|---|---|---|
| FS01 | 4,333/s, 8.4 / 24.4 ms | 3,945/s, 10.2 / 24.6 ms | 186/s, 327.9 / 611.4 ms | 439/s, 99.7 / 291.7 ms | 3.0 / 3.5 / 1.5 / 3.3 |
| LK01 | 13,640/s, 2.4 / 9.5 ms | 12,115/s, 3.3 / 9.1 ms | 3,136/s, 14.8 / 20.3 ms | 6,815/s, 6.3 / 12.5 ms | 2.5 / 3.3 / 1.1 / 3.6 |
| LK02 | 10,410/s, 3.2 / 12.6 ms | 9,713/s, 3.9 / 11.9 ms | 2,535/s, 18.5 / 22.4 ms | 5,498/s, 7.7 / 15.2 ms | 2.4 / 3.2 / 1.1 / 3.4 |
| LK03 | 21,113/s, 1.7 / 5.9 ms | 20,757/s, 1.7 / 6.0 ms | 6,363/s, 7.2 / 12.3 ms | 7,403/s, 6.3 / 10.4 ms | 1.4 / 1.6 / 1.1 / 2.6 |
| LK04 | 18,496/s, 1.9 / 6.9 ms | 18,040/s, 1.9 / 6.9 ms | 4,721/s, 9.9 / 14.0 ms | 7,310/s, 6.3 / 10.7 ms | 2.0 / 2.5 / 1.1 / 2.9 |
| LK05 | 26,469/s, 1.4 / 4.7 ms | 26,052/s, 1.4 / 4.8 ms | 5,392/s, 8.5 / 13.6 ms | 7,774/s, 6.0 / 9.9 ms | 1.8 / 2.0 / 1.1 / 2.7 |
| VC01 | 23,394/s, 1.5 / 5.2 ms | 22,955/s, 1.6 / 5.1 ms | 3,917/s, 11.6 / 16.6 ms | 7,380/s, 6.1 / 11.0 ms | 2.7 / 3.0 / 1.1 / 3.3 |
| VC02 | 21,912/s, 1.6 / 5.6 ms | 21,657/s, 1.7 / 5.4 ms | 3,804/s, 12.1 / 17.3 ms | 7,365/s, 6.0 / 10.9 ms | 2.6 / 3.0 / 1.1 / 3.3 |
| VC03 | 23,148/s, 1.6 / 5.1 ms | 21,314/s, 1.9 / 5.0 ms | 3,063/s, 14.9 / 22.3 ms | 6,432/s, 6.5 / 14.1 ms | 3.0 / 3.3 / 1.1 / 3.6 |
| EX01 | 3,193/s, 10.9 / 37.4 ms | 3,151/s, 10.9 / 37.6 ms | 199/s, 244.9 / 301.9 ms | 487/s, 95.9 / 145.0 ms | 2.0 / 2.2 / 1.1 / 3.2 |
| EX02 | 10,504/s, 3.2 / 12.3 ms | 10,343/s, 3.3 / 12.3 ms | 1,006/s, 46.5 / 79.5 ms | 2,560/s, 16.5 / 40.3 ms | 2.2 / 2.4 / 1.1 / 3.3 |
| EX03 | 2,907/s, 16.5 / 22.8 ms | 2,354/s, 20.2 / 30.2 ms | 113/s, 402.3 / 700.1 ms | 298/s, 146.7 / 301.4 ms | 3.9 / 3.9 / 1.1 / 3.2 |
| EX04 | 458/s, 108.0 / 133.2 ms | 294/s, 167.3 / 218.4 ms | 131/s, 362.7 / 446.2 ms | 276/s, 159.2 / 301.7 ms | 4.0 / 4.0 / 1.0 / 3.1 |
| EX05 | 11,072/s, 3.1 / 11.6 ms | 10,924/s, 3.1 / 11.6 ms | 1,162/s, 39.5 / 67.3 ms | 2,922/s, 13.7 / 33.7 ms | 2.1 / 2.3 / 1.2 / 3.4 |
| EX06 | 6,358/s, 5.8 / 17.2 ms | 5,534/s, 7.7 / 16.1 ms | 838/s, 55.1 / 98.6 ms | 1,697/s, 23.9 / 61.8 ms | 3.4 / 3.8 / 1.2 / 3.3 |
| EX07 | 2,112/s, 22.7 / 29.2 ms | 1,708/s, 28.1 / 36.0 ms | 120/s, 320.5 / 672.9 ms | 282/s, 178.0 / 285.7 ms | 3.9 / 3.9 / 1.2 / 3.1 |
| EX08 | 5,948/s, 7.9 / 11.5 ms | 3,058/s, 15.8 / 21.8 ms | 182/s, 223.9 / 467.2 ms | 402/s, 99.1 / 247.7 ms | 3.9 / 3.9 / 1.1 / 3.1 |
| SS01 | 24,907/s, 1.5 / 4.9 ms | 24,630/s, 1.5 / 4.9 ms | 5,417/s, 8.2 / 14.5 ms | 7,627/s, 6.1 / 10.5 ms | 1.7 / 1.8 / 1.2 / 2.8 |
| CM01 | 21,179/s, 1.7 / 5.8 ms | 20,822/s, 1.7 / 5.9 ms | 2,374/s, 19.7 / 23.7 ms | 5,265/s, 8.7 / 14.2 ms | 1.8 / 2.0 / 1.1 / 3.4 |
| CM02 | 21,132/s, 1.7 / 5.8 ms | 20,759/s, 1.7 / 5.9 ms | 3,531/s, 12.8 / 17.7 ms | 7,159/s, 6.0 / 12.0 ms | 1.8 / 2.0 / 1.2 / 3.6 |

| | Rust main | Rust before the round | JS single | JS cluster |
|---|---|---|---|---|
| Memory idle / peak (MiB) | 362 / 1,517 | 266 / 1,306 | 3,721 / 8,307 | 5,384 / 12,258 |
| process memory at the end (MiB) | 376 | 1,133 | 2,498 | 6,078 |

- One user: Rust main is 1.3-1.9x one JS process on lookups, validations, subsumption and translation and 1.6-12x on
  search (FS01) and expansions; before the round 1.1-1.8x and 1.6-9x.
- 50 users: Rust main is level with or faster than before on all 20 tests (11 of them within 3%). Expansions: EX08 3,058 -> 5,948/s (a call 15.8 -> 7.9 ms
  median), EX04 294 -> 458/s (167 -> 108 ms), EX03 2,354 -> 2,907/s, EX07 1,708 -> 2,112/s, EX06 5,534 -> 6,358/s.
  Lookups and validations 1-13% more requests a second, with fewer cores (LK01 12,115 -> 13,640/s on 3.3 -> 2.5 cores).
- EX04 is the test task 173 worked on (filtered RxNorm and LOINC requests read only the text's candidates instead of
  the whole list; it measured 262 -> 416/s with this script, `docs/bench/task173-search-ecl.md`). EX08 (SNOMED CT
  is-a + attribute filter + text filter, POSTed) doubled; which of the round's changes gave it was not separated.
- EX07 at one user is the one cell a little slower (276 -> 268/s, 2.4 -> 2.7 ms median); at 10 and 50 users it is
  faster. Within the noise of a 30 s cell at one user, not chased.
- On LK03-LK05, SS01, CM01 and CM02 Rust uses about 2 of its 4 cores at 21,000-27,000 requests per second: there the
  four-core k6 process may be the limit, not the server.
- Failed checks are the same share as before on every test (LK03 36%, CM02 7%, CM01 1.3%, others under 0.5% or none),
  and about the same on JS; the likely cause is the difference between these editions and the benchmark's data
  (not examined).
- Memory: the peak was reached during FS01 (text search) at 50 users (1,517 MiB; before 1,306, also at FS01 50 users).
  After each cell the scope held 420-760 MiB on main against 870-1,150 before: jemalloc hands freed pages back, glibc
  kept them (task 178). Why the transient peak is higher was not examined; per-thread arenas holding more at once is a
  guess. Nothing was killed for memory; the JS cluster peaked at 12.3 GiB of the 16 GiB limit.

## 3. Start-up on the Health Samurai data (`restart.sh`)

Time from process start to the first `/r4/metadata` answer. Rust re-run on main (`task179/restart-rs.sh`, the Rust
half of `restart.sh`); JS from task 171.

| | First start | Later start |
|---|---|---|
| Rust main | 8.5 s (builds its package store, 368 MB) | 0.9 s |
| Rust before the round | 10.3 s (the same store, 368 MB) | 1.2 s |
| JS single | 718 s | 14.4 s |

The first JS start builds a SQLite index of each package's value sets (`.valuesets-2.db`, 569 MB in all): 662 s for
VSAC's 7,877 value sets and 67 s for PHIN VADS's 1,967, using little CPU (about 67 CPU-seconds in all). Later starts
read the index: 2.8 s and 0.9 s for those two packages. The benchmark runs in section 2 each made a first JS start.

## 4. Task 180: the pool's thread order and jemalloc's page return

Branch `task180-arenas`: the request pool wakes the thread that became free last, and jemalloc no longer hands
offered pages back itself (`muzzy_decay_ms:-1`; the server returns everything after 60 s without requests).
Measured 2026-12-01 against main's binary (`task147/server-c178`), alternated, same scopes and scripts (answer
reuse on): `scale.sh` once at all levels and once more at 16 and 64 connections; the Health Samurai tests FS01,
EX04 and EX08 twice (not the other 17); task 157's upload plateau twice. Full tables and method:
`docs/bench/task180-arenas.md`.

| | main | branch |
|---|---|---|
| cheap, 1 / 4 / 64 / 256 connections | 2,661 / 12,107 / 24,024 / 24,154/s | 2,825 / 12,821 / 24,074 / 24,292/s |
| expand, 1 / 4 / 64 / 256 | 351 / 1,465 / 1,854 / 1,783/s | 504 / 1,609 / 1,908 / 1,830/s |
| replay, 1 / 4 / 64 / 256 | 2,624 / 11,604 / 20,421 / 19,951/s | 3,148 / 11,946 / 20,376 / 19,818/s |
| HS EX04, 1 / 50 users | 70, 74 / 451, 445/s | 109, 106 / 455, 453/s |
| HS EX08, 1 / 50 users | 715, 714 / 5,920, 5,936/s | 990, 1,012 / 5,900, 5,935/s |
| HS FS01, 50 users | 4,407, 4,278/s | 4,238, 4,352/s |
| scope memory, scaling run: start / end of floods / 70 s later (MiB) | 279 / 417 / 323 | 434 / 1,296 / 310 |
| scope memory, HS (3 tests): peak / end / 70 s later | 1,300 / 407 / 393 | 2,024 / 1,985 / 391 |
| upload plateau (RSS): highest / after 60 s / after 75 s idle | 1,093 / 653 / 651 | 991 / 1,144 / 650 |

The branch's extra memory under load is pages offered back with `MADV_FREE` that the kernel has not taken
(counted as `inactive_file` in the scope: 914 of its 1,178 MiB anonymous at the end of a scaling run). Under a 1
GiB limit the branch ran cheap and expansion floods at 64 connections with no OOM kill, at main's throughput or
above (24,262 and 1,915/s against 24,226 and 1,827/s).

