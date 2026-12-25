# Native point-operation performance

The benchmark exercises loinc.org 2.83 lookup of `8480-6` including its native STATUS property, and SNOMED CT International 20250201 subsumption of `22298006` by `404684003`. It checks the expected display, status property, and subsumption direction. All successful point responses must retain identical ordered Parameters across the two binaries. The mixed profile also checks a 50-row LOINC expansion at offset 200,000 against a 257,266-row edition. Every overload response must be a FHIR OperationOutcome with a `too-costly` issue.

## Request stages and admission

Set `X-FHIRsmith-Timing: 1` on an R4 or R5 CodeSystem `$lookup`, `$subsumes`, or `$validate-code` request to receive a `Server-Timing` header on successful responses. Each duration is in milliseconds. The header is absent by default.

| Metric | Interval |
| --- | --- |
| queue | Entry to worker admission through acquisition of the worker permit |
| body | HTTP body read after acquisition |
| dispatch | Submission to the blocking pool through start of its worker |
| work | Blocking task elapsed time with measured serialization subtracted |
| execute | Terminology engine call, included in work |
| resolve | Version selection calls, included in execute |
| edition | SQLite reader checkout, included in execute |
| open | Physical SQLite edition initialization, included in edition. Pool hits skip opening |
| probe | SNOMED closure membership checks, included in execute |
| serialize | JSON response construction |

Both point operations already use general admission. Only expansion and batch validation enter the additional long lane, which reserves at most `workers − 1` execution permits and `workers + queue − 1` admission permits. The general lane has `workers + queue` total admission permits and `workers` execution permits. At eight workers, long work can occupy seven workers but cannot occupy the eighth on its own. The shared worker queue can still fill under concurrent point traffic. The benchmark sends GETs. A slow POST body is a separate scenario because body reads already hold a worker permit.

## Reproduction

From the repository root, with the native editions installed at the paths used by `tools/benchmark_release.py` and `tools/benchmark_point_keepalive.py`:

```sh
runs=$(realpath ../.agent-scratch/fhirsmith-next/runs)
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_point_keepalive.py \
  --baseline "$runs/r5-wire-repair-01/server" \
  --head "$runs/point-performance/head" \
  --seconds 2 "$runs/point-keepalive-repeat"
```

The driver starts separate processes with isolated disk-backed manifests and sessions. It uses one persistent TCP connection per client, a short warm-up, and a closed-loop workload. Pure point cells use 1, 10 and 50 clients with queue capacity 64. The mixed case uses 7 lookup, 7 subsumption and 4 expansion clients with queue capacity 2. A client backs off 10 ms on each rejection. The server processes are eligible to run on CPUs 0–11, and the Python clients run on the same host. The result measures this deployment's client and server together. HEAD sends the timing header in every measured cell, so its wire overhead is included.

## Paired results

The run is archived in `runs/point-keepalive-final` under the disk-backed project scratch directory. It includes raw request timings in `samples.jsonl`, digests and metric summaries in `report.json`, and the frozen binaries and manifests. The selected HEAD predates the unrelated Belgian batch optimizer.

- Baseline SHA-256 `86f91741c5b51c74b18e3271bbefafc1db9e6fff1e6276ca205df7008e6d4239`
- Head SHA-256 `f8b252f6c02f39a0aa4a87f5858b34990bea9fdd0f8d341f18371ab5df5fe159`
- Edition `loinc-2.83-ko.db` SHA-256 `c8bf63e9ff7d86056494a319a77d78f005e89c136754a332b37848232e6f27b3`
- Edition `sct-intl-20250201-lo.db` SHA-256 `1e33c12c5f35f767454f844ae1bf3141c2f6b4f56c300de8660c518b47ab34df`

Pure requests returned HTTP 200 in all 24 cells with zero server connection closes. Point Parameters and the deep expansion rows matched across every cell.

| Workers | Clients | Operation | p50 ms baseline → HEAD | p95 ms baseline → HEAD | Success/s baseline → HEAD |
| ---: | ---: | --- | ---: | ---: | ---: |
| 2 | 1 | lookup | 3.48 → 0.61 | 4.75 → 0.90 | 277 → 1458 |
| 2 | 1 | subsumes | 2.13 → 0.27 | 3.63 → 0.61 | 418 → 2530 |
| 2 | 10 | lookup | 14.55 → 2.26 | 20.67 → 2.69 | 652 → 4273 |
| 2 | 10 | subsumes | 12.34 → 2.62 | 14.23 → 7.99 | 803 → 3014 |
| 2 | 50 | lookup | 72.51 → 24.35 | 81.26 → 32.02 | 684 → 2063 |
| 2 | 50 | subsumes | 61.38 → 6.92 | 67.77 → 26.62 | 818 → 5136 |
| 8 | 1 | lookup | 2.77 → 0.53 | 7.41 → 0.72 | 294 → 1661 |
| 8 | 1 | subsumes | 3.24 → 0.26 | 3.86 → 0.36 | 319 → 3336 |
| 8 | 10 | lookup | 14.32 → 1.65 | 18.96 → 3.65 | 677 → 5097 |
| 8 | 10 | subsumes | 10.84 → 1.27 | 13.58 → 5.87 | 906 → 4904 |
| 8 | 50 | lookup | 73.10 → 7.25 | 76.39 → 23.67 | 680 → 5296 |
| 8 | 50 | subsumes | 56.22 → 5.02 | 59.06 → 21.18 | 886 → 6707 |

Mixed requests produced the following successes and typed rejections. Latency includes successful calls only.

| Workers | Operation | HTTP 200 baseline → HEAD | HTTP 503 baseline → HEAD | p95 ms baseline → HEAD |
| ---: | --- | ---: | ---: | ---: |
| 2 | lookup | 482 → 1839 | 1104 → 1036 | 7.98 → 3.79 |
| 2 | subsumes | 508 → 863 | 1096 → 1172 | 7.82 → 3.90 |
| 2 | deep | 138 → 186 | 518 → 244 | 32.02 → 54.13 |
| 8 | lookup | 478 → 3544 | 668 → 429 | 18.76 → 5.51 |
| 8 | subsumes | 532 → 4288 | 707 → 715 | 16.03 → 3.57 |
| 8 | deep | 153 → 312 | 176 → 20 | 44.94 → 29.73 |

At 50 clients on two workers, lookup admission had a 28.70 ms p95, with 1.50 ms p95 in execute and 32.02 ms p95 observed by the client. At eight workers, the corresponding queue and execute p95s were 2.16 ms and 1.51 ms. These percentiles are computed separately. The remaining client-observed latency includes scheduling, HTTP transport, and contention with the same-host load driver. Eight-worker subsumption had 0.10 ms engine p95 and 0.01 ms closure-probe p95 at 50 clients. Mixed point traffic progressed on both worker counts. At eight workers both point p95 latencies and deep expansion p95 fell. At two workers deep expansion p95 increased as more expansions completed. These cells do not justify a second point admission lane.

After the last pure cell, RSS was 22.9 → 26.2 MiB with two workers and 41.5 → 57.2 MiB with eight. In the mixed profile at eight workers, RSS was 41.7 → 65.5 MiB. These are endpoint observations, with configured reader pooling and more completions during HEAD runs.

Checkout and version resolution rounded below 0.01 ms at p95 across the warmed point cells. Of 101,808 timed successes, 666 reported a physical open above header precision. The maximum reported open was 12.517 ms. Closure-probe p95 ranged from 0.01 to 0.02 ms across subsumption cells. The warmed repetitions do not emulate a cold SQLite or OS cache.
