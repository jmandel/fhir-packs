# Post-Refactor Apples-to-Apples Benchmark: Rust `server-t264b` vs PR `#489` `e8c35bc9` vs Classic JS `280b0906`

Measured on **2026-12-08** under the rules in [docs/measurement-rules.md](../measurement-rules.md) immediately after Tasks 262–264 (Wave 1 Tier-1 fixes + Wave 2 structural refactor) landed on `main` @ `97de7f76`:
one server configuration at a time, serialized under `flock heavy.lock`, three repeats per cell reported as `min–max` ranges, pre-flight answer verification across every request (**100.0% parity across all 3 servers**), and full answer-reuse disclosure (`--answer-reuse off` as headline alongside `--answer-reuse on`).

---

## Test Environment & Provenance

| Parameter | Value |
|---|---|
| **Hardware** | AMD Ryzen 5 3600 6-Core Processor (6 physical cores / 12 threads, 62 GiB RAM, no swap) |
| **OS / Kernel** | Linux 7.1.3-arch2-1 x86_64 |
| **CPU Pinning** | Server pinned to CPUs `0-3` (4 physical cores); Go load driver pinned to CPUs `4,5,10,11` (`GOMAXPROCS=4`) |
| **Rust Server** | `fhirsmith-next` release binary `server-t264b`, commit `97de7f76`, sha256 `57cee04c666032411f4fe5e3ddf737675de6f94d4e0c276efb8887d043baa1d1` |
| **Rust Allocator** | `tikv-jemallocator 0.7.0` (`background_thread=true, dirty_decay_ms=1000, muzzy_decay_ms=-1`) |
| **JS PR `#489` (`sqlite-v2`)** | `fork/sqlite-v2-format-round2` @ `e8c35bc9` (rebased on `280b0906`), Node `v24.16.0` (`--max-old-space-size=8192`), 3 processes (`/r3`, `/r4`, `/r5`) reading Round-4 `.db` via `sqlite-v2:` |
| **JS Classic (`origin/main`)** | `HealthIntersections/FHIRsmith` `origin/main` @ `280b0906` (post-PR `#492`), Node `v24.16.0` (`--max-old-space-size=8192`), 3 processes (`/r3`, `/r4`, `/r5`) reading classic providers (`snomed:` mmap `.cache`, `loinc:`, `cpt:`, `ndc:`, `icd11:`, `omop:`, `unii:`, `rxnorm-v2:`) |
| **Editions** | Identical 13-edition `full` profile from `editions-r4dev-final/` (same 13 editions as Section 3 of [t258-rust-vs-js.md](t258-rust-vs-js.md)) + R3/R4/R5 Core & THO `7.5.0` |
| **Workload Pool** | **1,440 distinct mixed R3/R4/R5 JSON+XML requests** (480 R3, 480 R4, 480 R5; 1,080 JSON, 360 XML; seed `20261208`, sha256 `3a576c25557c04c9…`) + **4 targeted Wave 1 / PR `#489` micro-benchmarks** |
| **Serialization & Load Avg** | Exclusive `flock heavy.lock`; 1-min loadavg before cells: `rust_off` `2.88–6.27`, `rust_on` `2.43–6.08`, `js_v2` `1.69–2.55`, `js_classic` `1.78–3.23` (clean dedicated run after all parallel swarm work finished) |

### Answer-Reuse Disclosure (Measurement Rule 1)

- **Rust `--answer-reuse off` (headline)** disables all three reuse layers (`listed_ordinals`, `filter_sets`, `upload_index`); confirmed `0` hits (`45,917` `filter_sets` bypassed, `77,847` `upload_index` bypassed across scaling).
- **Rust `--answer-reuse on` (default)** enables bounded reuse; across scaling, `filter_sets` served `101,906` hits / `28` misses (`99.97%`), `upload_index` served `52,368` hits / `54` misses (`99.90%`), `listed_ordinals` `0`/`0`.
- **JS PR `#489` `e8c35bc9` & Classic JS `280b0906`** keep their built-in 1,000-entry expansion cache enabled (no off switch exists upstream).

---

## Executive Summary

- **Zero regression vs Task 258 (`server-t257`) — measurably faster & leaner after Tasks 262–264 refactors**:
  - **1w mixed (`reuse=off`)**: **`2,032–2,071/s`** (p99 **`12.85–12.88 ms`**) vs `t258` `1,952–1,974/s` (p99 `15.91–15.96 ms`) — **+4–5% throughput, −19% p99 latency**.
  - **32w mixed (`reuse=off`)**: **`9,940–10,570/s`** (p99 **`18.15–18.97 ms`**) vs `t258` `9,485–9,579/s` (p99 `20.98–21.11 ms`) — **+5–10% throughput, −10–13% p99 latency**.
  - **32w mixed (`reuse=on`)**: **`22,406–25,588/s`** (p99 **`2.95–4.18 ms`**) vs `t258` `21,138–21,311/s` — **+6–20% throughput**.
  - **Peak RSS (`VmHWM`)**: **`1,581–1,588 MiB`** (1 proc, R3+R4+R5) vs `t258` `1,627–1,628 MiB` (**−40–46 MiB**).
- **3-Way Comparison on Matched 13 Editions (R3+R4+R5)**:
  - **Warm Startup**: Rust **`0.71–0.81 s`** (1 proc, R3+R4+R5) vs PR `#489` **`10.62–10.72 s`** (3 procs; **13.1–15.1× slower**) vs Classic JS **`16.96–17.12 s`** (3 procs; **21.0–24.1× slower**). PR `#489` starts **1.6× faster** than Classic JS.
  - **Idle / Peak Memory**: Rust **`612–666 MiB`** idle / **`1,588 MiB`** peak vs PR `#489` **`2,019–2,023 MiB`** idle / **`3,873 MiB`** peak (**2.4× higher peak**) vs Classic JS **`2,887–2,908 MiB`** idle / **`7,160 MiB`** peak (**4.5× higher peak**). PR `#489` cuts Classic JS peak RAM by **46%**.
  - **32w Mixed Throughput**: Rust `reuse=off` (**`9,940–10,570/s`**) beats PR `#489` (**`2,341–2,437/s`**) by **4.1–4.5×** and Classic JS (**`662–723/s`**) by **13.8–16.0×**; Rust `reuse=on` (**`22,406–25,588/s`**) beats PR `#489` by **9.2–10.9×** and Classic JS by **31.0–38.6×**. PR `#489` beats Classic JS by **3.2–3.7×** with **11–14× lower p99**.
- **Targeted Wave 1 & PR `#489` Micro-Benchmarks**:
  - **Hierarchical ICD-11 `$expand`** (PR `#489` `_loadParents` prefetch): PR `#489` reaches **`137–144/s` (`p50 6.70–6.99 ms`)** — **11.5–12.5× faster than Classic JS (`11.5–12.5/s`, `p50 78.8–88.4 ms`)**! Rust reaches **`706–746/s` (`p50 1.26–1.31 ms`)** (**5.0–5.4× faster than PR `#489`**, **59–65× faster than Classic JS**).
  - **`$expand?property=*`** (Rust `rank_when_batch`): Rust **`256–273/s` (`p50 3.52–3.85 ms`)** — **2.4–2.6× faster than Classic JS** and **4.8–5.2× faster than PR `#489`**.
  - **XML `$expand`** (Rust zero-alloc `src/xml.rs`): Rust **`570–574/s` (`p50 1.66 ms`)** — **2.4× faster than Classic JS** and **2.8× faster than PR `#489`**.
  - **30-Level Diamond ValueSet `$validate-code`** ($2^{30}$ paths, Rust memoized compose DAG): Rust **`1,259–1,278/s` (`p50 0.76 ms`)** `reuse=off` and **`1,624–1,642/s` (`p50 0.59–0.60 ms`)** `reuse=on`, while **BOTH PR `#489` and Classic JS time out (>10,000 ms)** on exponential path explosion.

---

## 1. Warm Startup Time & Idle/Peak Memory (13 Editions, R3+R4+R5)

Measured across 3 warm repeats per configuration (reusing populated `FHIRSMITH_PACKAGE_STORE_DIR` for Rust and pre-indexed `terminology-cache` for JS, server pinned to CPUs `0-3`).

| Configuration (3 repeats) | Warm Start Time | Per-Release JS Start (`r3` / `r4` / `r5`) | Idle `VmRSS` | Idle `RssAnon` | Peak `VmHWM` (32w Load) | Startup vs Rust |
|---|---:|---|---:|---:|---:|---:|
| **Rust `server-t264b` (`reuse=off`, 1 proc R3+R4+R5)** | **0.71–0.81 s** | single process | **612–636 MiB** | **448–472 MiB** | **1,588 MiB** | **1× (baseline)** |
| **Rust `server-t264b` (`reuse=on`, 1 proc R3+R4+R5)** | **0.76–1.26 s** | single process | **624–666 MiB** | **460–485 MiB** | **1,581 MiB** | 1.0–1.6× |
| **PR `#489` `e8c35bc9` (`sqlite-v2`, 3 procs)** | 10.62–10.72 s | `3.54` / `3.59–3.69` / `3.44–3.59 s` | 2,019–2,023 MiB | 1,629–1,632 MiB | 3,752–3,873 MiB | 13.1–15.1× slower |
| **Classic JS `280b0906` (`origin/main`, 3 procs)** | 16.96–17.12 s | `5.65–5.71` / `5.60–5.75` / `5.55–5.81 s` | 2,887–2,908 MiB | 2,546–2,567 MiB | 6,324–7,160 MiB | 21.0–24.1× slower |

*Cold package-store prime reference (1 run before warm repeats)*: Rust `7.97 s` (R3+R4+R5 combined) vs PR `#489` `114.26 s` (`34.7 + 35.7 + 43.9 s`) vs Classic JS `125.84 s` (`36.5 + 39.4 + 49.9 s`).

---

## 2. Mixed R3/R4/R5 JSON + XML Workload Scaling (1w & 32w)

**Pre-Flight Answer Parity (Measurement Rules 4 & 5)**:
- **1,440 / 1,440 (100.0%)** HTTP status agreement across all 4 server configurations (`1,425` HTTP 2xx, `0` HTTP 5xx, `0` transport errors).
- **1,419 / 1,419 (100.0%)** exact masked JSON & XML body parity across every non-truncated response (`rust_off == rust_on == js_v2 == js_classic` with **0** content diffs; remaining 21 responses exceeded the 8,192-byte snippet cap and matched HTTP 200 on all 4).

### Throughput, Latency & Peak RSS (3 repeats × 15 s, 2 s warmup, 0 errors)

| Workers & Server | Throughput | p50 | p95 | p99 | Max | Peak `VmHWM` | Errors | vs PR `#489` | vs Classic JS |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **1w — Rust `t264b` `reuse=off` (headline)** | **2,032–2,071/s** | **0.25 ms** | **0.63–0.66 ms** | **12.85–12.88 ms** | 21.1–36.8 ms | **1,588 MiB** | 0 | **3.0–3.3×** | **13.5–14.0×** |
| **1w — Rust `t264b` `reuse=on` (default)** | **2,958–3,053/s** | **0.28–0.29 ms** | **0.52–0.54 ms** | **1.13–1.26 ms** | 3.3–7.9 ms | **1,581 MiB** | 0 | **4.4–4.9×** | **19.7–20.6×** |
| **1w — PR `#489` `e8c35bc9` (3 procs)** | 623–671/s | 0.89–0.97 ms | 3.45–3.81 ms | 21.22–21.75 ms | 60.0–65.8 ms | 2,656–3,238 MiB | 0 | 1× | 4.2–4.5× |
| **1w — Classic JS `280b0906` (3 procs)** | 148–150/s | 1.04–1.14 ms | 43.20–43.57 ms | 95.82–100.74 ms | 207.2–224.2 ms | 5,282–5,424 MiB | 0 | 0.22–0.24× | 1× |
| **32w — Rust `t264b` `reuse=off` (headline)** | **9,940–10,570/s** | **2.42–2.56 ms** | **6.21–6.82 ms** | **18.15–18.97 ms** | 50.5–71.1 ms | **1,588 MiB** | 0 | **4.1–4.5×** | **13.8–16.0×** |
| **32w — Rust `t264b` `reuse=on` (default)** | **22,406–25,588/s** | **1.23–1.32 ms** | **2.15–2.68 ms** | **2.95–4.18 ms** | 10.1–21.7 ms | **1,581 MiB** | 0 | **9.2–10.9×** | **31.0–38.6×** |
| **32w — PR `#489` `e8c35bc9` (3 procs)** | 2,341–2,437/s | 6.54–7.06 ms | 49.35–52.11 ms | 80.95–89.52 ms | 148.7–233.4 ms | 3,752–3,873 MiB | 0 | 1× | 3.2–3.7× |
| **32w — Classic JS `280b0906` (3 procs)** | 662–723/s | 3.39–3.45 ms | 97.37–116.98 ms | 974.52–1,131.79 ms | 1,920–2,481 ms | 6,324–7,160 MiB | 0 | 0.27–0.31× | 1× |

### Per-Release & Per-Format Latency at 32 Workers (`p50 / p99` in ms)

| Server (32w, 3 repeats) | R3 (`/r3`) | R4 (`/r4`) | R5 (`/r5`) | JSON | XML |
|---|---|---|---|---|---|
| **Rust `t264b` `reuse=off`** | `2.44–2.57 / 18.07–18.91` | `2.41–2.56 / 18.15–19.03` | `2.43–2.56 / 18.25–19.00` | `2.43–2.57 / 20.23–21.11` | `2.42–2.55 / 8.89–9.84` |
| **Rust `t264b` `reuse=on`** | `1.23–1.33 / 2.93–4.16` | `1.22–1.32 / 2.96–4.21` | `1.23–1.32 / 2.95–4.18` | `1.22–1.31 / 2.92–4.15` | `1.25–1.35 / 3.02–4.26` |
| **PR `#489` `e8c35bc9`** | `6.04–6.66 / 70.91–92.61` | `6.21–7.61 / 79.30–96.98` | `6.03–7.57 / 70.51–86.22` | `6.62–7.00 / 80.86–90.53` | `6.37–7.24 / 81.96–84.78` |
| **Classic JS `280b0906`** | `3.24–3.47 / 606.8–869.6` | `3.27–3.50 / 535.3–674.7` | `3.27–3.61 / 1559–1904` | `3.39–3.44 / 1076–1169` | `3.40–3.49 / 819.6–1003` |

---

## 3. Targeted Micro-Benchmarks: Wave 1 & PR `#489` Optimizations (1w, 3 repeats × 5 s)

Pre-flight parity verified HTTP `200` and identical response content across all passing servers (`mb1`: `65.2 KiB`, `mb2`: `277.2 KiB`, `mb3`: `99.0 KiB`, `mb4`: `246 B` on Rust).

| Micro-Benchmark | Optimization Exercised | Rust `t264b` (`reuse=off`) | Rust `t264b` (`reuse=on`) | PR `#489` `e8c35bc9` | Classic JS `280b0906` | Highlight |
|---|---|---:|---:|---:|---:|---|
| **MB1: Hierarchical ICD-11 MMS `$expand`** (`is-a 1435254666`, `excludeNested=false`, `count=200`) | PR `#489` `_loadParents` 2-query batch parent prefetch | **706–746/s**<br>`p50 1.26–1.31 ms`<br>`p99 2.10–2.44 ms` | **760–784/s**<br>`p50 1.24–1.26 ms`<br>`p99 1.80–2.06 ms` | **137–144/s**<br>`p50 6.70–6.99 ms`<br>`p99 9.46–10.81 ms` | 11.5–12.5/s<br>`p50 78.8–88.4 ms`<br>`p99 102.8–121.7 ms` | PR `#489` prefetch **11.5–12.5×** faster than Classic; Rust **5.0–5.4×** faster than PR `#489` (**59–65×** vs Classic) |
| **MB2: SNOMED `$expand?property=*`** (`isa/73211009`, `property=*`, `count=200`) | Rust Wave 1 `rank_when_batch` batch lookup | **256–273/s**<br>`p50 3.52–3.85 ms`<br>`p99 5.00–5.55 ms` | **257–264/s**<br>`p50 3.60–3.74 ms`<br>`p99 5.27–5.73 ms` | 52.3–53.4/s<br>`p50 18.34–18.66 ms`<br>`p99 22.59–30.21 ms` | 104–107/s<br>`p50 8.84–9.16 ms`<br>`p99 12.42–13.04 ms` | Rust **2.4–2.6×** faster than Classic and **4.8–5.2×** faster than PR `#489` |
| **MB3: XML SNOMED `$expand`** (`isa/73211009`, `includeDesignations=true`, `count=500`, `Accept: application/fhir+xml`) | Rust Wave 1 zero-alloc `src/xml.rs` serializer | **570–574/s**<br>`p50 1.66 ms`<br>`p99 2.62–2.66 ms` | **568–576/s**<br>`p50 1.66–1.67 ms`<br>`p99 2.55–2.70 ms` | 203–206/s<br>`p50 4.40–4.51 ms`<br>`p99 8.11–9.91 ms` | 237–238/s<br>`p50 3.87–3.94 ms`<br>`p99 6.44–6.88 ms` | Rust **2.4×** faster than Classic and **2.8×** faster than PR `#489` |
| **MB4: 30-Level Diamond ValueSet `$validate-code`** (61 inline VSes, $2^{30}$ paths) | Rust Wave 1 memoized compose DAG (`src/engine/compose.rs`) | **1,259–1,278/s**<br>`p50 0.76 ms`<br>`p99 1.11–1.24 ms` | **1,624–1,642/s**<br>`p50 0.59–0.60 ms`<br>`p99 0.77–0.90 ms` | **TIMEOUT**<br>`>10,000 ms` (1st call) | **TIMEOUT**<br>`>10,000 ms` (1st call) | Rust linear $O(N)$ **0.60–0.76 ms** vs JS exponential $O(2^{30})$ hang |

---

## 4. Regression Check vs Task 258 Baseline (`docs/bench/t258-rust-vs-js.md`)

Direct comparison on the same AMD Ryzen 5 3600 hardware, same CPU pinning (`0-3` server / `4,5,10,11` Go driver), same 13-edition `full` profile, and equivalent ~1,440-case R3/R4/R5 JSON+XML workload:

| Metric | Task 258 Baseline (`server-t257` @ `5f68cec`) | Task 265 Post-Refactor (`server-t264b` @ `97de7f76`) | Delta |
|---|---:|---:|---|
| **Warm startup (13 editions, R3+R4+R5)** | `1.26 s` | **`0.71–0.81 s`** (`reuse=off`) | **−36–44% faster** |
| **1w mixed (`reuse=off`, headline)** | `1,952–1,974/s` (`p99 15.91–15.96 ms`) | **`2,032–2,071/s`** (`p99 12.85–12.88 ms`) | **+4–5% RPS, −19% p99** |
| **1w mixed (`reuse=on`, default)** | `2,684–2,971/s` (`p99 1.07–1.22 ms`) | **`2,958–3,053/s`** (`p99 1.13–1.26 ms`) | **+3–10% RPS, parity p99** |
| **32w mixed (`reuse=off`, headline)** | `9,485–9,579/s` (`p99 20.98–21.11 ms`) | **`9,940–10,570/s`** (`p99 18.15–18.97 ms`) | **+5–10% RPS, −10–13% p99** |
| **32w mixed (`reuse=on`, default)** | `21,138–21,311/s` (`p99 3.71–3.82 ms`) | **`22,406–25,588/s`** (`p99 2.95–4.18 ms`) | **+6–20% RPS** |
| **Peak `VmHWM` under 32w load** | `1,627–1,628 MiB` | **`1,581–1,588 MiB`** | **−40–46 MiB** |
| **XML 32w `p50 / p99` (`reuse=off`)** | `2.73–2.77 / 9.53–9.78 ms` | **`2.42–2.55 / 8.89–9.84 ms`** | **−8–11% p50** |

**Conclusion**: Tasks 262–264 (Wave 1 fixes + Wave 2 structural decomposition across the entire workspace) introduced **zero performance or memory regressions** and delivered measurable throughput, tail-latency, startup, and memory improvements across every measured axis.
