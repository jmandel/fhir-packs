# Head-to-Head Benchmark: Rust `server-t257` vs JS FHIRsmith `sqlite-v2` (`1add6c51`)

Measured on **2026-12-07** under the rules in [docs/measurement-rules.md](../measurement-rules.md):
one server configuration at a time, serialized with `flock heavy.lock`, three repeats per cell
reported as `min–max` ranges, pre-flight answer verification across every request, and full
disclosure of answer-reuse layers (`--answer-reuse off` as headline alongside `--answer-reuse on`).

## Test Environment & Provenance

| Parameter | Value |
|---|---|
| **Hardware** | AMD Ryzen 5 3600 6-Core Processor (6 physical cores / 12 threads, 62 GiB RAM, no swap) |
| **OS / Kernel** | Linux 7.1.3-arch2-1 x86_64 |
| **CPU Pinning** | Server pinned to CPUs `0-3` (4 physical cores); load generator / replay driver pinned to CPUs `4,5,10,11` (2 physical cores / 4 threads) |
| **Rust Server** | `fhirsmith-next` release binary `server-t257`, commit `5f68cec` (`src/` tree `52e2cc1e3b15`), sha256 `162535c5419e2e640dc2652e3fe126c7354996380af9336bd0864329c5c51a61` |
| **Rust Toolchain & Allocator** | `rustc 1.100.0 (0ef1bc386 2026-11-09) (Arch Linux rust 1:1.100.0-1)`, `tikv-jemallocator 0.7.0` (`background_thread=true, dirty_decay_ms=1000, muzzy_decay_ms=-1`) |
| **JS Control** | FHIRsmith PR #489 (`sqlite-v2-format-round2` synced with upstream `origin/main` `604b9c39`), commit `1add6c51`, tracked worktree clean (`true`), Node `v24.16.0` (`--max-old-space-size=8192`) |
| **Load Generators** | Serial replay: `tools/replay_r4_report.py` (`fhirsmith-harness/replay`); Multi-worker scaling: compiled Go HTTP/1.1 keep-alive driver (`go version go1.27.4-X:nodwarf5 linux/amd64`, `GOMAXPROCS=4`) |
| **Editions** | Identical Round-4 `tx-terminology/1` SQLite files from `editions-r4dev-final/` (31 editions for Startup & Replay; 13-edition `full` profile for R3/R4/R5 Scaling) |
| **Serialization & Load Avg** | Exclusive `flock heavy.lock`; 1-min loadavg before cells: Stage 1 `1.74–8.93`, Stage 2 `1.99–7.70` (includes self-load from preceding cell on 12-thread CPU) |
| **Raw JSON Artifacts** | `stage1_startup_replay.json` & `stage2_scaling.json` under `.agent-scratch/fhirsmith-next/task258/bench-summary/` |

### Answer-Reuse Disclosure (Measurement Rule 1)

- **Rust `--answer-reuse off`** disables all three reuse layers (`listed_ordinals`, `filter_sets`, `upload_index`) and is the **headline** number in every table below.
- **Rust `--answer-reuse on`** (default) enables those three bounded layers; exact hit/miss counts from `GET /metrics/answer-reuse` are reported for each benchmark.
- **JS `1add6c51` (`sqlite-v2`)** keeps its built-in 1,000-entry expansion cache on (no off switch exists upstream).

---

## Executive Summary

- **Warm Startup (31 editions, `editions-r4dev-final/`)**: Rust starts R3+R4+R5 in a single process in **2.38–2.42 s** vs JS **11.26–11.54 s** (R4 only) and **12.75–12.96 s** (R5 only) — **4.7–4.9× faster** per release and **9.9–10.3× faster** for combined R4+R5.
- **Cold Startup (empty package cache)**: Rust builds its package store and opens all 31 editions in **29.05–29.58 s** vs JS **56.28–60.87 s** (R4) + **54.43–56.68 s** (R5) (**3.8–4.0× faster** combined).
- **Idle & Active Memory**: On 31 editions, Rust settles to **531–590 MiB** idle RSS (serving R3+R4+R5 in 1 process) vs JS **3345–3364 MiB** combined for R4+R5 (**~6× lower**). Under 1–32 worker mixed R3/R4/R5 JSON+XML load (13 editions), Rust peaks at **1628 MiB** (`VmHWM`) vs JS **4131 MiB** combined across 3 release processes (**2.5× lower peak RSS**).
- **Serial IG Publisher Replay (100% non-metadata parity)**:
  - **R4 (3,534 calls)**: Rust (`reuse=off`) finishes in **1.86–2.24 s** vs JS **4.77–5.01 s** (**2.1–2.7× faster**, **2.8–4.6× lower p99**).
  - **R5 (206 calls)**: Rust (`reuse=off`) finishes in **0.11–0.13 s** vs JS **2.13–2.28 s** (**16.4–20.7× faster**).
- **Multi-Worker Concurrency Scaling (1, 16, 32 workers; 1,445 distinct mixed R3/R4/R5 JSON+XML cases; 0 errors)**:
  - With **answer reuse OFF (headline)**, Rust scales from **1,952–1,974/s** (1w) to **9,305–9,352/s** (16w) and **9,485–9,579/s** (32w), beating 3 JS `sqlite-v2` Node processes (**2,731–2,762/s** at 32w) by **3.9–4.0×** at 16w and **3.4–3.5×** at 32w, with **6.4× lower p95** and **3.1× lower p99** at 32w.
  - With **answer reuse ON (default)**, Rust reaches **21,138–21,311/s** at 32w (**7.7–7.8×** JS) with p99 **3.71–3.82 ms** (**~17× lower** than JS **65.25–66.68 ms**).

---

## 1. Cold & Warm Startup Time and Idle/Peak Memory

Measured on the full 31-edition `config/replay.t1.local.json` manifest resolved against `editions-r4dev-final/`
via `tools/gate/t1_manifest.py ... replay` (3 repeats each, server pinned to CPUs `0-3`).

- **Cold**: Rust starts from an empty `FHIRSMITH_PACKAGE_STORE_DIR`; JS starts from fresh copies of `~/.fhir/packages/` with no pre-built `.valuesets-2.db`, `.conceptmaps-2.db`, or `text-indexes.db`.
- **Warm**: Rust reuses the populated `FHIRSMITH_PACKAGE_STORE_DIR`; JS reuses its indexed `terminology-cache`.
- JS staging time (`js_oracle.prepare()` copying core/THO/CPT/NDC/ICD-11 files before spawning `node`) is excluded from `Start Time` (`1.8–3.1 s` per release).

| Configuration (3 repeats) | Start Time | Idle `VmRSS` | Idle `RssAnon` | Startup `VmHWM` | vs Rust |
|---|---|---|---|---|---|
| Rust `server-t257` (cold, empty pstore, **R3+R4+R5** in 1 proc) | 29.05–29.58 s | 500–543 MiB | 371–403 MiB | 4630–4646 MiB* | 1× (baseline) |
| JS `1add6c51` R4 only (cold, fresh pkg index, 1 proc) | 56.28–60.87 s | 1611–1622 MiB | 1282–1299 MiB | 1611–1622 MiB | 1.9–2.1× slower |
| JS `1add6c51` R5 only (cold, fresh pkg index, 1 proc) | 54.43–56.68 s | 1762–1797 MiB | 1421–1457 MiB | 1762–1835 MiB | 1.8–2.0× slower |
| JS `1add6c51` R4 + R5 combined (cold, 2 procs) | 112.96–115.38 s | 3379–3413 MiB | 2709–2750 MiB | 3379–3452 MiB | 3.8–4.0× slower |
| Rust `server-t257` (warm pstore, **R3+R4+R5** in 1 proc) | 2.38–2.42 s | 531–590 MiB | 351–396 MiB | 4619–4644 MiB* | 1× (baseline) |
| JS `1add6c51` R4 only (warm pkg + text index, 1 proc) | 11.26–11.54 s | 1604–1644 MiB | 1276–1315 MiB | 1604–1644 MiB | 4.7–4.9× slower |
| JS `1add6c51` R5 only (warm pkg + text index, 1 proc) | 12.75–12.96 s | 1719–1741 MiB | 1378–1400 MiB | 1719–1741 MiB | 5.3–5.4× slower |
| JS `1add6c51` R4 + R5 combined (warm, 2 procs) | 24.00–24.50 s | 3345–3364 MiB | 2676–2694 MiB | 3345–3364 MiB | 9.9–10.3× slower |

*Note on Rust `Startup VmHWM`*: While opening and verifying the 31 SQLite edition files (~25 GiB on disk), Rust's
Linux `VmHWM` transiently peaks at ~4.6 GiB during parallel SHA-256 verification and mmap/index reads before
`jemalloc` decays resident memory back to **500–590 MiB** (`RssAnon` **351–403 MiB**) once ready. Because JS
serves one FHIR release per Node process, serving both R4 and R5 requires two Node processes (**~3.35 GiB** combined
idle RSS vs **~0.55 GiB** for Rust's single multi-release process).

---

## 2. Serial IG Publisher Replay (R4: 3,534 calls; R5: 206 calls)

Full recorded IG Publisher transcripts (`igcorpus/corpus/calls` × `builds.txt`), replayed serially via
`tools/replay_r4_report.py capture ... --pace serial --session client --cache-id-header-only` (3 repeats each,
fresh server per repeat, server on CPUs `0-3`, driver on CPUs `4,5,10,11`).

**Answer parity (Measurement Rule 5)**: Verified with `tools/label_differences.py` on Repeat 1 captures:
- **R4**: **3,494 of 3,534** strict match vs JS `1add6c51` (all 40 diffs are server-identity `metadata`; **0** non-metadata diffs; both Rust and JS match `2,804 of 3,479` historical recordings identically).
- **R5**: **203 of 206** strict match vs JS `1add6c51` (all 3 diffs are `metadata`; **0** non-metadata diffs; both match `165 of 203` recordings identically).

| Workload & Server (3 repeats) | Wall Time | Throughput | p50 | p95 | p99 | Max | Post-Run `VmRSS` | Peak `VmHWM` | Errors | Speedup |
|---|---|---|---|---|---|---|---|---|---|---|
| R4 (3,534 calls) — Rust `reuse=off` (headline) | 1.86–2.24 s | 1,578–1,900/s | 0.27–0.28 ms | 0.71–1.41 ms | 3.96–5.77 ms | 33.3–59.9 ms | 757–801 MiB | 4616–4634 MiB | 0 | 2.1–2.7× vs JS |
| R4 (3,534 calls) — Rust `reuse=on` (default) | 1.80–1.93 s | 1,831–1,963/s | 0.26–0.29 ms | 0.67–0.73 ms | 3.50–3.86 ms | 21.9–26.6 ms | 760–866 MiB | 4590–4639 MiB | 0 | 2.5–2.8× vs JS |
| R4 (3,534 calls) — JS `1add6c51` (`sqlite-v2`) | 4.77–5.01 s | 705–741/s | 0.55–0.58 ms | 2.46–2.71 ms | 16.14–18.19 ms | 65.1–79.3 ms | 1801–1840 MiB | 1808–1840 MiB | 0 | 1× (control) |
| R5 (206 calls) — Rust `reuse=off` (headline) | 0.11–0.13 s | 1,585–1,873/s | 0.26–0.29 ms | 0.95–2.52 ms | 5.67–6.37 ms | 7.8–9.0 ms | 656–701 MiB | 4611–4644 MiB | 0 | 16.4–20.7× vs JS |
| R5 (206 calls) — Rust `reuse=on` (default) | 0.11–0.13 s | 1,585–1,873/s | 0.26–0.32 ms | 0.96–1.13 ms | 6.62–10.48 ms | 10.5–15.9 ms | 655–714 MiB | 4616–4628 MiB | 0 | 16.4–20.7× vs JS |
| R5 (206 calls) — JS `1add6c51` (`sqlite-v2`) | 2.13–2.28 s | 90–97/s | 0.94–1.02 ms | 6.14–6.23 ms | 41.95–45.53 ms | 877.6–982.0 ms | 1808–1837 MiB | 1813–1837 MiB | 0 | 1× (control) |

**Rust answer-reuse activity (`--answer-reuse on`, Repeat 1)**:
- R4: `listed_ordinals` `5` hits / `36` misses (`12.2%`), `filter_sets` `0`/`10`, `upload_index` `79`/`313` (`20.2%`).
- R5: `listed_ordinals` `0`/`1`, `filter_sets` `0`/`0`, `upload_index` `5`/`44` (`10.2%`).
- Because IG Publisher traffic has low repetition inside layer capacities, Rust `reuse=off` and `reuse=on` perform within ~3–15% of each other on serial replay, and both are **2.1–2.8× faster on R4** and **16–21× faster on R5** than JS `1add6c51`.

---

## 3. Multi-Worker Concurrency Scaling (1, 16, 32 Workers) — Mixed R3/R4/R5 JSON + XML

**Workload pool**: **1,445 distinct requests** (sha256 `287a28f6e98078b1…`, seed `20261207`)
balanced across all three FHIR releases (**484 R3**, **481 R4**,
**480 R5**) and both wire formats (**1060 JSON**, **385 XML**
via `Accept: application/fhir+xml` and `POST Content-Type: application/fhir+xml`), covering:
- SNOMED CT `$lookup`, `$validate-code`, ECL `$expand` (`<<`, role groups, cardinality, `HISTORY-MIN`), SCG `$lookup`/`$validate-code`/`$subsumes`
- LOINC `$lookup`, `$validate-code`, multi-axis `$expand`
- RxNorm, NDC, ICD-11 MMS, UNII, and OMOP `$lookup` / `$validate-code`
- Core & THO ValueSet `$expand` / `$validate-code`, VCL `$expand`, UCUM & BCP-47 `$validate-code`, and inline `ConceptMap/$translate`

**Setup**: Identical 13 Round-4 `sqlite-v2` `.db` editions from `editions-r4dev-final/` (`cpt-2023`, `loinc-2.83`, `loinc-2.82`,
`rxnorm-03022026`, `sct-intl-20260701`, `sct-us-20250901`, `sct-test-20250909`, `ndc-20261117`, `icd11-{mms,icf,foundation}-2026-01`,
`omop-20240716`, `unii-2024-06-22`) plus R3/R4/R5 core and THO `7.5.0`.
- **Rust**: 1 process serving `/r3`, `/r4`, `/r5` on CPUs `0-3` (warm startup `1.26 s`).
- **JS `1add6c51` (`sqlite-v2`)**: 3 Node processes (one each for `/r3`, `/r4`, `/r5`, opening all 13 `.db` files directly via `sqlite-v2:` with zero copies) pinned to CPUs `0-3` (cold startup `47.5s` / `49.6s` / `45.0s`).
- **Cells**: 2 s warmup + 15 s measured closed-loop per cell, 3 repeats per worker level (`1, 16, 32`), HTTP/1.1 keep-alive.

**Pre-flight Answer Parity (Measurement Rules 4 & 5)**:
- **1,445 / 1,445 (100.0%)** HTTP status agreement (`1,433` HTTP 2xx on both servers; **0** HTTP 5xx; **0** transport errors).
- **1,355 / 1,355 (100.0%)** exact masked content parity across every non-truncated JSON (`972/972`) and XML (`383/383`) response (the remaining 90 responses exceeded the preflight logger's 4,000-byte snippet cap and matched HTTP 200 status on both servers).

### Throughput, Latency & Peak RSS by Concurrency (3 repeats × 15 s)

| Workers & Server | Throughput | p50 | p95 | p99 | Max | Peak `VmHWM` | Errors | Throughput vs JS |
|---|---|---|---|---|---|---|---|---|
| 1w — Rust `reuse=off` (headline, 1 proc) | 1,952–1,974/s | 0.24–0.25 ms | 0.56–0.57 ms | 15.91–15.96 ms | 21.7–23.1 ms | 1628 MiB | 0 | 2.6–2.9× |
| 1w — Rust `reuse=on` (default, 1 proc) | 2,684–2,971/s | 0.28–0.31 ms | 0.61–0.68 ms | 1.07–1.22 ms | 7.3–9.0 ms | 1627 MiB | 0 | 3.6–4.4× |
| 1w — JS `1add6c51` (`sqlite-v2`, 3 procs) | 682–747/s | 0.70–0.78 ms | 2.83–3.12 ms | 21.56–22.59 ms | 57.9–70.0 ms | 3003–3797 MiB | 0 | 1× |
| 16w — Rust `reuse=off` (headline, 1 proc) | 9,305–9,352/s | 1.16–1.18 ms | 3.62–3.77 ms | 18.53–18.74 ms | 50.9–52.5 ms | 1628 MiB | 0 | 3.9–4.0× |
| 16w — Rust `reuse=on` (default, 1 proc) | 20,158–20,324/s | 0.71–0.72 ms | 1.41–1.43 ms | 2.33–2.36 ms | 11.5–13.2 ms | 1627 MiB | 0 | 8.4–8.7× |
| 16w — JS `1add6c51` (`sqlite-v2`, 3 procs) | 2,348–2,395/s | 2.46–2.56 ms | 27.34–28.00 ms | 45.15–46.05 ms | 82.0–120.2 ms | 3910–4106 MiB | 0 | 1× |
| 32w — Rust `reuse=off` (headline, 1 proc) | 9,485–9,579/s | 2.71–2.74 ms | 6.39–6.55 ms | 20.98–21.11 ms | 55.9–61.5 ms | 1628 MiB | 0 | 3.4–3.5× |
| 32w — Rust `reuse=on` (default, 1 proc) | 21,138–21,311/s | 1.46 ms | 2.55–2.58 ms | 3.71–3.82 ms | 11.5–14.7 ms | 1627 MiB | 0 | 7.7–7.8× |
| 32w — JS `1add6c51` (`sqlite-v2`, 3 procs) | 2,731–2,762/s | 5.23–5.60 ms | 41.54–42.37 ms | 65.25–66.68 ms | 129.3–132.0 ms | 4115–4131 MiB | 0 | 1× |

### Per-Release (R3 / R4 / R5) and Per-Format (JSON / XML) Latency at 32 Workers (p50 / p99)

| Server (32w, 3 repeats) | R3 (`/r3`) | R4 (`/r4`) | R5 (`/r5`) | JSON | XML |
|---|---|---|---|---|---|
| Rust `reuse=off` (32w) | 2.73–2.76 / 20.95–21.12 ms | 2.70–2.71 / 21.01–21.26 ms | 2.68–2.75 / 20.74–21.30 ms | 2.70–2.73 / 23.31–23.72 ms | 2.73–2.77 / 9.53–9.78 ms |
| Rust `reuse=on` (32w) | 1.48–1.49 / 3.82–3.98 ms | 1.44–1.45 / 3.61–3.78 ms | 1.45 / 3.60–3.74 ms | 1.44–1.45 / 3.69–3.82 ms | 1.50–1.51 / 3.71–3.82 ms |
| JS `sqlite-v2` (32w) | 6.33–7.58 / 64.70–79.14 ms | 4.19–5.47 / 59.55–67.82 ms | 4.33–4.50 / 55.29–65.74 ms | 4.96–5.42 / 62.44–65.63 ms | 5.79–6.12 / 65.02–73.43 ms |

### Scaling Memory & Answer-Reuse Notes

- **Memory**:
  - Rust `reuse=off` (1 process, R3+R4+R5): idle `VmRSS` **780 MiB** → end `VmRSS` **1202 MiB** (`RssAnon` **525 MiB**), peak `VmHWM` **1628 MiB**.
  - Rust `reuse=on` (1 process, R3+R4+R5): idle `VmRSS` **696 MiB** → end `VmRSS` **1090 MiB** (`RssAnon` **519 MiB**), peak `VmHWM` **1627 MiB**.
  - JS `sqlite-v2` (3 processes, R3+R4+R5): idle combined `VmRSS` **2101 MiB** → end combined `VmRSS` **4074 MiB** (`r3`: 1439, `r4`: 1334, `r5`: 1302 MiB), combined peak `VmHWM` **4131 MiB** (max single process **1446 MiB**).
- **Answer-reuse disclosure for `rust_reuse_on` in Section 3**: Because the 1,445-case pool contains 24 distinct ECL expressions, 6 LOINC multi-axis ValueSets, and 3 inline ConceptMaps that repeat over 15 s at 10k–21k req/s, `filter_sets` served **150,101 hits / 23 misses** (`99.98%`) and `upload_index` served **37,525 hits / 21 misses** (`99.94%`) across the run. With all reuse layers disabled (`rust_reuse_off`, headline), every filter and upload is recomputed on every request and Rust still delivers **3.4–3.9× higher throughput** and **6.4–7.4× lower p95 latency** than 3 JS `sqlite-v2` processes at 16–32 workers.
- **XML wire overhead**: At 32 workers, Rust XML latency (`p50` `2.73–2.77 ms` off / `1.50–1.51 ms` on) tracks JSON closely (`p50` `2.70–2.73 ms` off / `1.44–1.45 ms` on), with **0** XML errors across all releases.

---

## 4. Reproducing These Benchmarks

All timed runs must be serialized under `heavy.lock` so concurrent builds do not distort results:

```bash
# Stage 1: Cold/warm startup + idle/peak RSS + 3-repeat serial R4/R5 IG Publisher replay
flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock \
  python3 ~/hobby/.agent-scratch/fhirsmith-next/task258/bench-run/stage1_startup_replay.py

# Stage 2: 1/16/32-worker mixed R3/R4/R5 JSON+XML scaling (3 repeats x 15s, Go keep-alive driver)
flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock \
  python3 ~/hobby/.agent-scratch/fhirsmith-next/task258/bench-run/stage2_scaling.py

# Replay parity verification (exact R4/R5 diff ledger vs JS 1add6c51)
python3 tools/label_differences.py <rust-r4-candidate> \
  ~/hobby/.agent-scratch/igcorpus/corpus/calls \
  ~/hobby/.agent-scratch/engine-pr-draft/replay/builds.txt \
  --js-run <js-r4-candidate> --ledger labels-r4.jsonl
```
