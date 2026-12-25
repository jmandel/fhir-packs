# R4 terminology performance

On 17 November 2026, the release served the same ordered LOINC answers as both pinned FHIRsmith providers in all 270 warm comparison calls. The 301-entry batch took **13.19 ms** at the median, down from **75.25 ms** before the prefetch change. The SQLite-v2 reference took 28.06 ms and the built-in reference took 30.31 ms. All three returned the same 301 validation results, including the code, edition and display in each entry. [Release samples](../../benchmarks/release.jsonl.gz) · [Baseline samples](../../benchmarks/baseline.jsonl.gz)

A subsequent LOINC run retained all three ordered answer digests after the lookup and filter changes. Warm medians were 8.46 ms at offset 200,000, 24.28 ms for Uzbek supplement search and 12.75 ms for the 301-code batch. The full SNOMED International 20250201 implicit ValueSet has 519,624 members. Five measured offsets matched independent SQLite reads, including a page crossing from active to historical concepts. Offset 200,000 took 7.54 ms at the median of seven requests. [LOINC samples](../../../.agent-scratch/fhirsmith-next/runs/loinc-final-bench/samples.jsonl) · [SNOMED offset measurements](../../../.agent-scratch/fhirsmith-next/runs/edition-qa/wildcard-ordinals.json)

An additional mixed expansion requested offset 257,264 before fetching any neighboring page. The request crossed from the final two rows of LOINC 2.83 into explicitly selected procedural codes, with an exclusion, a duplicate, Uzbek display selection, designations and a typed property. Complete raw rows matched the corresponding independent segments. Five requests through the boundary and past the end took a median 2.83 ms on the warm local server. [HTTP control](../../tools/acceptance.py) · [Results](../../../.agent-scratch/fhirsmith-next/runs/mixed-deep-01/acceptance.log)

The [point-operation study](POINT-PERFORMANCE.md) covers queue time, worker counts and persistent HTTP clients. The [VSAC study](VSAC-INDEX-PERFORMANCE.md) covers large extensional ValueSets. The [Health Samurai results](TX-BENCHMARK.md) cover the independent k6 workload and its input editions.

The integrated binary `65aaa16a` repeated the cross-release LOINC controls. All four ordered answer digests agreed across R4 and R5 for the direct offset, Uzbek supplement search, 301-code validation and the 32,768-member typed supplement. This one-pair run checked correctness with two warm observations per operation. [Per-release controls](../../../.agent-scratch/fhirsmith-next/runs/perf-integrated-01/paired-wires/report.json)

## Measured workloads

Times are loopback HTTP milliseconds through receipt of the complete body. Each arm ran in three new processes. Each process handled one initial and ten warm requests per workload. The table pools 30 warm samples per cell and gives median / p95 / p99. The latter two use ceiling ranks. At this sample size, p99 is the maximum. The last column divides the reference median by the Rust median.

| Workload | Rust release | FHIRsmith SQLite-v2 | FHIRsmith built-in | SQLite-v2 / Rust · built-in / Rust |
|---|---:|---:|---:|---:|
| LOINC 2.83, offset 200,000, count 50 | 8.55 / 11.90 / 12.92 | 15.29 / 147.98 / 148.60 | 962.00 / 1097.07 / 1518.24 | 1.79× · 112.51× |
| LOINC 2.83, Uzbek supplement, text filter `qon`, count 10 | 24.59 / 31.28 / 32.12 | 76.57 / 88.00 / 89.77 | 64.05 / 82.88 / 90.01 | 3.11× · 2.60× |
| 301 distinct active LOINC codes, CodeSystem batch validation | 13.19 / 18.46 / 18.58 | 28.06 / 153.19 / 185.57 | 30.31 / 118.66 / 145.99 | 2.13× · 2.30× |

The runner compared complete expansion rows in their returned order, including every projected field. The deep page starts at `LP266161-1`. The first localized row is `100716-0`, “Quritilgan qon tomchisida prostata spetsifik antigen miqdori.” The reference omitted the optional total on both truncated pages. Rust computed 257,266 and 6,852 respectively. The expansions therefore match on page contents while differing on the envelope. For batches, the runner preserved entry order and compared every nested output parameter, sorting only parameters by name. [Runner and workload definitions](../../tools/benchmark_release.py)

| Ordered workload answer | SHA-256 of canonicalized result |
|---|---|
| Deep page, all 50 rows | `c9202f9785d7f10ac5cfc8777bbbdd72110f5d1e3ba7213bada53ea852c2e9f9` |
| Localized page, all 10 rows | `e137fd7abd681e775c166ce2804c2a73f577f801fec69090ffae9b56724ab797` |
| All 301 validation entries | `99698c4f3983a0629c644e836c36a8a7b762cde974658c9a84977a2ee8d77875` |

**TX-004.** The original batch prefetched lookup properties, relationships and designations for active codes whose validation needed only the primary display and activity. The optimized batch selects these fields together. It retains full facts for inactive code diagnostics, isolates the projected cache to the operation and loads names for display-bearing entries. Across the three runs, the Rust batch medians went from 74.9 / 74.1 / 79.4 ms to 15.3 / 12.9 / 13.0 ms. Median process CPU during a batch fell from 75 to 10 ms, with 10 ms tick resolution. The deep-page median changed from 8.24 to 8.55 ms and localized search from 23.51 to 24.59 ms. The batch change adds no ordering stage to expansion. [Edition and snapshot regression tests](../../tests/editions.rs)

### Original Belgian Publisher batch

The separate `inami.fhir.be.ereferral@release-3.0.0~hl7-be#44` test submitted the original 301 SNOMED codings with their supplied displays and per-entry input parameters. All three arms used International 20250201 and three fresh processes, with five warm repetitions per process. Rust’s warm median / p95 was 43.07 / 87.27 ms, SQLite-v2’s was 35.57 / 64.18 ms and built-in’s was 51.25 / 121.72 ms. All 301 decisions, ordered codes, resolved editions and selected displays agreed with both references and the historical capture. Of the complete entries, 296 agreed. The other five differed in the diagnostic message and issue listing alternative displays, at zero-based positions 148, 150, 156, 170 and 178. These timings describe a separate compatibility workload and do not establish a same-answer speedup. [Publisher samples](../../benchmarks/publisher.jsonl.gz)

### Process startup, memory and cold data

The workload order rotated across nine fresh processes per arm, giving three genuinely first-operation samples per workload. Each server answered only the metadata readiness probe before the first timed operation. The table lists the three observations in milliseconds. The preliminary OS cache state was shared across arms. The long first localized SQLite-v2 request includes construction of its in-process supplement search indexes. [Initial runs](../../benchmarks/release.jsonl.gz) · [Additional fresh starts](../../benchmarks/fresh-process.jsonl.gz)

| First operation | Rust | SQLite-v2 | Built-in |
|---|---:|---:|---:|
| Deep page | 10.1 / 10.6 / 16.7 | 176.9 / 174.8 / 173.7 | 1608.5 / 2012.9 / 1567.3 |
| Localized search | 26.3 / 26.4 / 27.2 | 8945.4 / 7971.7 / 8002.3 | 599.3 / 600.3 / 598.4 |
| 301-entry batch | 14.6 / 14.2 / 14.0 | 257.0 / 237.6 / 240.7 | 748.4 / 684.8 / 650.6 |

| Median across three starts | Ready wall time, ms | Ready private / RSS, MiB | After serial workload private / RSS, MiB |
|---|---:|---:|---:|
| Rust | 102 | 41 / 45 | 56 / 60 |
| SQLite-v2 | 1,574 | 305 / 347 | 669 / 712 |
| Built-in | 2,695 | 567 / 609 | 869 / 912 |

For a separate Rust index-cold control, the runner copied the LOINC edition, word index and ordinal index to private files on the SSD. Before each of nine fresh processes it synced and evicted those files and verified **zero resident bytes for all three** with `fincore`. The three first-request times per case were 19.4 / 24.5 / 20.9 ms for the deep page, 94.8 / 91.6 / 80.7 ms for localized search and 21.4 / 23.5 / 23.7 ms for the batch. The service executable, supplement SQLite index and filesystem metadata could remain cached. No system-wide cache eviction was required. [Private-index samples](../../benchmarks/private-index.jsonl.gz)

### Overload and recovery

With two workers and a two-request queue, three synchronized bursts each offered 24 requests split evenly among deep page, supplement search, batch and point validation. They completed in 56.2 / 53.8 / 73.6 ms. Across all three bursts, 15 requests returned verified HTTP 200 answers and 57 returned HTTP 503 OperationOutcome responses. The slowest rejection took 8.0 ms. The first validation submitted immediately after each burst returned 200 in 3.2 / 4.5 / 2.6 ms, followed by a complete valid 301-entry batch in 13.4 / 12.4 / 12.5 ms. Aggregate successful throughput during the three admission bursts was 82 requests/s. This measures a short overload and recovery, not sustained capacity. [Burst and recovery samples](../../benchmarks/release.jsonl.gz)

A second three-burst run used `CodeSystem/$lookup` for LOINC 8480-6 with the STATUS property as its cheap probe. All six admitted concurrent lookups returned identical Parameters in 6.8–15.0 ms. The 24-client bursts completed in 79.8 / 57.4 / 70.0 ms, with 15 successes and 57 HTTP 503 responses overall. Immediately after each burst, lookup succeeded in 3.1 / 3.0 / 3.8 ms and the batch succeeded in 12.5 / 13.0 / 12.3 ms. [Lookup burst samples](../../benchmarks/lookup-overload.jsonl.gz)

### Hierarchies and finite URI values

**TX-006.** International SNOMED 20250201 returned the same complete membership as pinned SQLite-v2 for descendants of 404684003 (124,411 unique codes), descendants of 243796009 (5,004), is-a 442083009 (37,543) and is-a 260419006 (277). Nictiz #103/#104/#107 and Danish #580/#591 each returned the same 50 full wire rows on a deep-first call, the matching slice of a wider 79-row call, and a repeat after an unrelated page. The offsets were 62,205 / 2,502 / 18,771 / 18,771 / 138. The first 1,000 codes on the large hierarchies can differ in order and identity across implementations. No member vanished from the complete sets. Danish #591 now agrees with history on all 277 ordered flat entries. [Complete-set digests, offsets and closure tests](../../tests/editions.rs)

**TX-005.** Swiss health-dossier #16–21 and #116–121 matched the full historical ValueSets after dropping generated resource ID, expansion identifier and timestamp. Their two repeated groups contained 4 / 3 / 1 / 2 / 2 / 3 entries. The URI provider preserved the inline display, versionless dependency and closed result for finite lists. Whole-system expansion returned HTTP 422 for counts 0, 1 and 50. [URI operation controls](../../src/engine/tests.rs)

## Reproduction

Linux 7.1.3, AMD Ryzen 5 3600 (6 cores, 12 threads), 62.7 GiB physical RAM and Samsung 970 EVO NVMe, ext4 over dm-crypt. Each server ran alone within the benchmark on logical CPUs 6 and 7, on separate physical cores, using the `schedutil` governor. Background work continued on this shared machine. FHIRsmith was Node 24.16.0, the same pinned worktree for both engines. Rust was built with `cargo build --release`, rustc 1.99.0. Client was Python 3.14.8 over loopback, with a fresh HTTP connection for each call. Memory is `Private_Clean + Private_Dirty` and RSS from `smaps_rollup`. CPU uses process user + system ticks. [Pinned FHIRsmith](https://github.com/HealthIntersections/FHIRsmith/tree/d03ebc17dd39a4933923f008042be0a7ce3c3dd4)

The Rust and PR arms read the same 930,770,944-byte LOINC 2.83 edition. Rust’s ordinal and word sidecars were 2,351,104 and 42,758,144 bytes. The 13,541,376-byte supplement index already existed at startup. The built-in arm used its native LOINC 2.83 database, rebuilt from the cached 379 database with the pinned `tx-import loinc upgrade-text-index` command. Building the 1,528,839-name index took 76.7 seconds, excluding the file copy. The shared Uzbek input SHA-256 was `de75ea56621a06895ba8924c314002bb6f3826b9b5f5e960db140e7ed4db3da5`. Source and ordinal hashes are in the manifest. [Round-one manifest](../../config/round-one.local.json)

From the repository root, with the pinned PR worktree and caches in the sibling `.agent-scratch` directory:

```sh
cargo build --release
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_release.py --point-validation --out ../.agent-scratch/fhirsmith-next/runs/tx-release-new
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_release.py --publisher --warm 5 --out ../.agent-scratch/fhirsmith-next/runs/tx-publisher-new
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_release.py --arms rust --warm 0 --repeats 9 --index-cold-dir ../.agent-scratch/fhirsmith-next/cold-private-new --out ../.agent-scratch/fhirsmith-next/runs/tx-cold-new
cargo test --test editions publisher_hierarchy_windows -- --ignored
cargo test --test editions code_only_batch -- --ignored
cargo test rfc3986
```

The built-in timing uses `Loinc_2.83-379-ti.db`. If the old cache link is missing, prepare the private comparison copy on the same SSD:

```sh
scratch=$(realpath ../.agent-scratch)
dbdir="$scratch/fhirsmith-next/benchmark-cache"
mkdir -p "$dbdir"
cp --reflink=auto --no-clobber "$scratch/engine-rebase-1112/dbs/Loinc_2.83-379.db" "$dbdir/Loinc_2.83-379-ti.db"
(cd "$scratch/engine-pr-fixes/cut" && "$HOME/.nvm/versions/node/v24.16.0/bin/node" tx/importers/tx-import.js loinc upgrade-text-index -d "$dbdir/Loinc_2.83-379-ti.db")
```

Use `--warm 0 --repeats 6` for the six additional process-cold sets and `--arms rust --warm 1` for the three lookup probe bursts. Each output directory must be new. The runner freezes the executable in that directory, records full first responses, releases each process and checks ordered answer digests. The baseline executable SHA-256 was `752ddfb4188b4ec1d1c9508f05a6e308398c86f1016d0f47ffe0c810e7edf5ed`, the release was `0e7814c9fae94ac4c355b43be6b94ca05669a047ca208aa743b6586f024a1e73`. These are focused performance gates. Per-statement SQLite counts, spill bytes, internal queue delay and longer-run tail stability need separate instrumentation before setting production SLOs. The sustained mixed test below measures completed HTTP throughput.

### Sustained mixed concurrency

A warmed release process handled **4,893 successful requests in 60.03 seconds** with three closed-loop clients. Each client cycled through lookup, the offset-200,000 expansion, Uzbek supplement search, and the 301-entry batch. All ordered answers and both expansion totals matched the controls. There were no rejections or timeouts in this phase. The server used 62.45 process CPU seconds, or 1.04 cores on average. Sampled RSS started at 64.2 MiB, peaked at 81.8 MiB and ended at 71.1 MiB. [Per-request samples and one-second process snapshots](../../../.agent-scratch/fhirsmith-next/runs/sustained-mixed-02)

| Operation | Successful steady calls | Steady p50 / p95 / p99, ms | Successful overload calls | Overload p50 / p95 / p99, ms |
|---|---:|---:|---:|---:|
| LOINC lookup 8480-6, STATUS | 1,223 | 7.45 / 10.78 / 12.92 | 1,137 | 3.72 / 10.54 / 13.24 |
| Offset 200,000, count 50 | 1,224 | 41.48 / 53.27 / 67.06 | 148 | 41.75 / 53.93 / 59.19 |
| Uzbek supplement search, count 10 | 1,223 | 53.44 / 71.52 / 95.86 | 191 | 57.94 / 75.97 / 82.10 |
| 301-entry validation | 1,223 | 38.36 / 53.20 / 68.28 | 244 | 47.21 / 66.15 / 70.92 |

The same process then served 16 clients for 10.04 seconds. Every client paused 20 ms after rejection. All 1,720 admitted responses matched. All 5,846 rejections were HTTP 503 with a FHIR `too-costly` issue, with p50 / p95 / p99 of 0.57 / 3.08 / 4.35 ms. No other status occurred. Successful throughput rose from 81.51 to 171.36 responses/s as reserved admission let inexpensive lookups account for 66% of successes. The two rates describe different admitted mixes. Process CPU was 12.73 seconds and RSS ended at 71.2 MiB. The subsequent sequential recovery lookup, batch, deep page and supplement search all succeeded in 4.18, 15.08, 8.51 and 23.40 ms respectively.

The three expansion and batch digests come from the cross-provider controls above. For lookup, the pinned `LookupWorker` loaded the same global Uzbek supplement. Its response includes the versioned `used-supplement` parameter and has digest `59e8c1d58b8aeed1d20ad6e0f130858a4c3d3ac491d9266ea265f0b7ecf791e5`. [Pinned lookup output](../../../.agent-scratch/fhirsmith-next/runs/sustained-mixed-01/full-loinc-status.json)

Reproduce on Linux with the local LOINC release and indexed supplement. The runner freezes the executable, starts it with two workers, a two-request queue and CPU affinity 6,7, and opens a fresh loopback connection per request. It records per-call latency through receipt of the body, validates it, and then issues the client's next request. Process RSS is sampled once per second, so short-lived peaks between samples may be higher. The timed run used release SHA-256 `6f1bb4b228b39c9c90810e6fa5d638e0a0b4ef47d2df4a85521c37eca6bbcbcf` on the shared host described above. These local measurements do not establish sustained production capacity.

```sh
cargo build --release --locked
python3 tools/benchmark_mixed.py ../.agent-scratch/fhirsmith-next/runs/mixed-repeat \
  --seconds 60 --clients 3 --overload-seconds 10 --overload-clients 16
```

A second process running the same binary completed 2,605/2,605 correct requests in 30.02 steady seconds, followed by 786 correct responses and 2,897 typed rejections in 5.08 overloaded seconds. Its successful lookup p99 was 8.87 ms steady and 16.73 ms under overload. Overloaded localized-search p99 reached 140.86 ms across 95 successes, compared with 82.10 ms in the longer run. The first recovery lookup completed 14.49 ms after the last overload response; all four recovery answers had been checked by 92.19 ms. [Repeat samples](../../../.agent-scratch/fhirsmith-next/runs/sustained-mixed-03)

After the expansion, lookup and search fixes, the same four answer digests held for 2,210 steady responses over 30.05 seconds. Under 16-client overload, 672 requests succeeded and 2,795 received a typed 503. The next lookup, batch, deep page and supplement search all succeeded within 97 ms of the end of overload. This repeat overlapped other verification work on the shared machine. [R24 mixed-load samples](../../../.agent-scratch/fhirsmith-next/runs/sustained-mixed-04)

## Paired R4 and R5 execution and hydration

The two endpoints served the same LOINC 2.83 edition and the same supplement resources. Three ascending pairs of fresh processes alternated the release served first. Each process ran on CPUs 6 and 7, with two workers, a two-request queue, and fresh loopback connections. A preliminary process built the shared on-disk supplement indexes. The timed processes reused those files with a warm filesystem. Each release contributed 30 warm samples to each operation. [Manifests, raw first responses, latencies and RSS snapshots](../../../.agent-scratch/fhirsmith-next/runs/paired-wire-final-02)

| Operation | R4 p50 / p95 / p99, ms | R5 p50 / p95 / p99, ms |
| --- | ---: | ---: |
| LOINC offset 200,000, count 50 | 8.88 / 11.70 / 16.11 | 8.85 / 16.03 / 16.04 |
| Uzbek supplement text search, count 10 | 24.22 / 25.86 / 27.20 | 24.08 / 25.32 / 25.34 |
| 301-entry LOINC validation batch | 13.38 / 17.80 / 24.63 | 13.25 / 24.70 / 25.10 |
| Supplement with typed properties, offset 19,977, count 50 | 60.39 / 67.78 / 74.11 | 60.37 / 61.13 / 61.36 |

Every response matched its checked ordered answer digest. The first three digests match the prior release baseline. The typed supplement has 32,768 members selected from the edition by an independent SQLite query. Each page reports that total and returns the independently selected 50 codes and displays with the versioned supplement provenance. The R4 response carries cross-version extensions. The R5 response uses native property declarations and row properties, with the same integer and complete Coding values. The digest includes the declarations, row order, displays and typed properties, with common digest `632014f2f6db19061ab8e722a40f1414369af115e99161effb53344af6649229`.

R4 readiness RSS was 142.9–144.8 MiB and rose to 178.7–182.9 MiB after all operations. R5 readiness RSS was 142.7–144.8 MiB and ended at 178.6–182.7 MiB. These are two RSS snapshots per process. The measurement checks page-sized output and process hydration costs while exercising a much larger selection. It has no tracing of SQLite statement counts or transient RSS between snapshots.

The executable SHA-256 is `86b7af7f10627e8a024626e9779fbb5886b55dd119d8fbbb16719fe6bb5f1445`. The LOINC database SHA-256 is `c8bf63e9ff7d86056494a319a77d78f005e89c136754a332b37848232e6f27b3`.

```sh
cargo build --release --locked
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_wire_releases.py \
  ../.agent-scratch/fhirsmith-next/runs/paired-wire-new
```


The final replay executable (`8ba699b193fc277834974e4e1dafec0660fc0e8584f3b595b4e36b9c03e6149c`) repeated the full three-pair benchmark. R4/R5 medians in milliseconds were 8.73/8.88 for the direct offset, 24.19/24.27 for Uzbek search, 12.80/12.92 for the 301-code batch and 60.58/60.65 for the deep typed-property page. All 240 warm responses retained their ordered digests. [Per-request samples, cold controls and RSS](../../../.agent-scratch/fhirsmith-next/runs/final-dual-frozen-bench)

### Reusing native predicates across readers

On the local pinned International 20250201 database, `concept is-a 404684003` returned 124,412 ordinals. Each repetition used two separately opened native readers and a fresh catalog filter cache. In an optimized build with a warm OS file cache, materializing the ordered set took 15.01, 14.77 and 14.88 ms. Looking up the same set from the second reader took 1.14, 2.12 and 1.72 µs with shared read locking and insertion-order eviction. [Raw measurements](../../../.agent-scratch/fhirsmith-next/runs/point-research/filter-reuse.log) The test asserts both readers obtained the same immutable allocation. These timers cover native predicate lookup or construction, excluding connection checkout, request parsing, paging and FHIR projection.

Run `cargo test --release --lib repeated_native_filter_on_distinct_connections -- --ignored --nocapture`. The default fixture is `../.agent-scratch/engine-rebase-1112/dbs/sct-intl-20250201-lo.db`. Set `FHIRSMITH_EDITION_DIR` to select another directory containing that edition.

### Ranked text within a native selection

Loopback R4 `ValueSet/$expand` requests used the International 20250201 SNOMED and multilingual LOINC 2.83 editions, two server workers, one persistent HTTP client and a warm file cache. Both binaries ran under the shared measurement lock. The table gives median wall time in milliseconds for ten returned concepts at offset zero. The SNOMED follow-up used 21 measured requests per cell. The LOINC run used six. Each cell excluded one warm-up.

| Selection and text | Total | Frozen baseline | Constrained ranking |
| --- | ---: | ---: | ---: |
| SNOMED disease hierarchy, `pain`, English | 445 | 6.20 | 3.46 |
| SNOMED pain hierarchy, `pain`, English | 860 | 7.55 | 3.69 |
| SNOMED disease hierarchy, `chest pain`, English, active only | 14 | 6.68 | 2.81 |
| LOINC CLASS=CHEM, `blood`, English, active only | 4,597 | 981.17 | 130.60 |
| LOINC CLASS=CHEM, `sang`, French | 1,091 | 132.08 | 20.10 |

All 15 paired HTTP cases returned identical totals and ordered system, version, code and display at offsets 0, 250 and 10,000. For the LOINC English page at offset 250, medians were 992.51 and 136.62 ms. A separate native regression compares every ranked ordinal with the complete edition ranking intersected after sorting. It also checks count-only, middle, last and past-end pages. SNOMED uses the edition-wide one-token word-count cutoff before applying request membership. Language filtering and scoring retain their original rules.

Baseline SHA-256 was `f8b252f6c02f39a0aa4a87f5858b34990bea9fdd0f8d341f18371ab5df5fe159`; candidate SHA-256 was `7fa05191adab3cedff90b87b900910458d903056b38d4e037f003f01bc5f4402`. The persistent run directory `../.agent-scratch/fhirsmith-next/runs/ranked-search-within/` contains the scripts, binaries or baseline manifest references, ordered response projections and individual timings. Run `cargo test --release --lib selective_pages_preserve_edition_rank_and_global_cutoff -- --ignored` with the pinned editions to repeat the full-order and paging control.

### Belgian batch profile and binding change

The original 301-entry Belgian SNOMED request uses one edition reader across its entry-specific views. A warm request on the frozen pre-pooling binary called `Edition::open` once. Callgrind attributed 86.05 million of its 239.59 million instructions to the shared Parameters accessor (inclusive). Prefetch looked up the same missing system, version and ValueSet defaults by scanning the full parent envelope inside the entry loop. The batch now binds those defaults once and still resolves each entry’s overrides, private resources and display independently. After reader pooling and the binding change, the same warm request opened zero readers. The accessor accounted for 13.02 million of 109.13 million instructions. The raw measured responses were byte-identical. These instruction counts describe one request under instrumentation. [Baseline and optimized profiles](../../../.agent-scratch/fhirsmith-next/runs/point-research)

| Original 301 SNOMED Codings | Warm p50 | Warm p95 |
| --- | ---: | ---: |
| Frozen R27 binary | 29.48 ms | 31.09 ms |
| Reader and point-operation changes | 23.34 ms | 24.93 ms |
| With batch envelope bound once | 15.38 ms | 22.03 ms |

Each row uses three fresh processes and eight warm measurements per process on CPUs 6 and 7. All 72 request results had the same digest, including ordered decisions, displays and diagnostics. The earlier SQLite-v2 reference median was 35.57 ms in a different run and its five documented diagnostic differences still qualify that comparison. Run `tools/benchmark_release.py --publisher --arms rust --warm 8 --repeats 3 --binary PATH --out DIRECTORY` for each frozen arm. [Digests and warm samples](../../benchmarks/belgian-batch-bindings.json)

### Public-data base/head regression check

The pull-request workflow separately builds the base and head in release mode on one runner. A generated SQLite edition exercises read-only native lookup and 301-entry validation without clinical packages. Four fresh base/head process pairs alternate which binary runs first. Each client checks complete response equality over keep-alive connections. The provisional threshold fails a workload only when the median paired slowdown exceeds both 25% and 0.15 ms. The workflow retains its measured JSON as an artifact and renders it into the job summary. The sample file below came from a local run with frozen binaries. On the integrated executable, a same-binary negative control passed both gates (paired median changes −3.2% and −3.9%). GitHub-hosted runner variability has yet to be measured. [Negative control](../../../.agent-scratch/fhirsmith-next/runs/perf-integrated-01/ci-null/report.json) [Runner](../../tools/benchmark_pr.py) · [Workflow](../../.github/workflows/point-performance.yml) · [Local sample](../../benchmarks/point-pr-sample.json)

```sh
python3 tools/benchmark_pr.py --base path/to/base-server --head path/to/head-server --out "$FHIRSMITH_RUNS/paired-pr"
python3 tools/benchmark_pr.py --render benchmarks/point-pr-sample.json
```

### Numeric offsets into broad SNOMED hierarchies

On the International 20250201 edition, the server read broad single-clause hierarchy pages directly from the stored descendant posting. For an inclusive selection it emitted the root first, then the remaining IDs in the established order. The active cutoff applied before the returned total and page. Selections of at most 4,096 members kept the existing ordered walk.

The table shows median loopback R4 HTTP latency in milliseconds. Each case used three fresh processes per binary and seven additional requests per process on the same connection, two server workers and a warm OS file cache. Each process received the indicated offset on its first clinical request. Response checks covered the expansion total and all fields of every ordered member. All 288 responses agreed within their case.

| Clause and page | Total | First request, base → direct | Warm request, base → direct |
| --- | ---: | ---: | ---: |
| `is-a 404684003`, offset 0, count 10 | 124,412 | 26.59 → 4.84 | 2.50 → 1.08 |
| `is-a 404684003`, active, offset 100,000, count 10 | 124,412 | 23.57 → 4.44 | 2.48 → 0.90 |
| `descendent-of 404684003`, active, count 0 | 124,411 | 20.83 → 3.38 | 1.72 → 0.21 |
| `<< 64572001`, offset 200,000, count 10 | 88,123 | 15.02 → 3.47 | 1.12 → 0.22 |
| `< 64572001`, active, offset 80,000, count 10 | 88,122 | 16.47 → 4.30 | 2.01 → 0.86 |
| `is-a 22253000`, offset 1,000, count 10, small ordered-walk control | 1,270 | 8.12 → 8.00 | 0.87 → 0.88 |

The dedicated frozen binaries, HTTP samples and request runner are in `../.agent-scratch/fhirsmith-next/runs/closure-paging/`. Base SHA-256 is `0473d5acedf5a8ad03906b2c024ada1766dc4f90d03af8d1fa8b5ee6609ba618` and direct-read SHA-256 is `dcf302ddeb2be242b6120a7b5a49d7616acd7a3c02b0b3b3693619e42a8772c1`. Run `cargo test --release --lib compressed_pages_match_compiled_single_clause_order -- --ignored` to compare first, middle, last, count-only and past-end pages to complete compiled selections with both activity settings. The native control uses the pinned fixture under `FHIRSMITH_EDITION_DIR`.

## EX03 with a matching SNOMED word index

This supplementary comparison uses the same integrated binary (`65aaa16aebd2c421109b1635f6025c33cec0d999f43df6d2a468c62b4100e39e`) in both arms. Both private manifests point to the exact International SNOMED 20260701 database used for the formal Health Samurai run. Its SHA-256, `e77868e2fbb7251885cad32ccecd386d5367cf57dafd5b2bda33ebcb5777f794`, matched the formal manifest and the database adjacent to the proposed sidecar. Those database paths resolve to the same inode. The base data contained 534,402 concept rows and no embedded word tables. The sidecar format `text-match/1`, system, full edition and concept count matched, and SQLite integrity checking passed. The index SHA-256 is `c2bbad186af231c2870d470c64d65a00fd8777a410dcecbed426cac960dc55f9`.

Both arms ran the unchanged published `k6/EX/EX03.js` at revision `78bdffa769e21ac5d654f5dad412d1becf9d7e57` with 50 users for 30 seconds under the shared measurement lock. Each arm used a fresh server with no separate warmup workload. The script chooses filters and counts randomly, so the matched deterministic page checks are a separate part of the experiment. The formal manifest and database paths were untouched.

The runner compared a `.words` sidecar, which tx-terminology/1 files do not have; it is removed (`git show 6920050:tools/benchmark_ex03_words.py`).

```sh
runs=$(realpath ../.agent-scratch/fhirsmith-next/runs)
samurai="$runs/healthsamurai"
words=$(realpath ../.agent-scratch/engine-text-1116/tc/sct-intl-20260701-lo.db.words)
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_ex03_words.py \
  "$runs/perf-integrated-01/server" "$samurai/manifest.json" "$words" \
  "$samurai/upstream" "$samurai/k6-v1.6.1-linux-amd64/k6" \
  "$runs/ex03-words-repeat"
```

| Arm | Iterations | Requests/s | p50 ms | p95 ms | p99 ms | Failed checks |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fallback | 263 | 6.20 | 5,201.11 | 20,203.53 | 24,575.17 | 0 |
| Adjacent word index | 9,879 | 327.72 | 144.46 | 202.78 | 353.98 | 0 |

Neither arm had failed HTTP requests. The deterministic checks used both published counts, 20 and 100, for each sampled term. Each arm's 20-row page was a prefix of its own 100-row page. Only `carbapenem` and `hidradenocarcinoma` matched the full normalized fallback body at both counts. Normalization removed the generated expansion identifier and timestamp.

| Filter | Exact total fallback → indexed | Shared identities at count=100 | Same ordered page |
| --- | ---: | ---: | --- |
| diabetes | 964 → 964 | 57/100 | No |
| a | 8,262 → 8,263 | 54/100 | No |
| di | 110,148 → 110,148 | 39/100 | No |
| dia | 3,858 → 3,858 | 53/100 | No |
| infection | 4,042 → 4,042 | 4/100 | No |
| carbapenem | 130 → 130 | 100/100 | Yes |
| hidradenocarcinoma | 6 → 6 | 6/6 | Yes |

The indexed path selects candidate IDs from word and stem postings. For a single SNOMED text token it uses edition-wide word counts to shortlist descriptions for detailed scoring. The fallback path applies a designation scan or trigram lookup and ranks the matches it finds. The matching index delivers substantially higher throughput and changes both rankings and one observed total. Its results remain separate from the formal fallback matrix and do not establish drop-in response parity.

Raw bodies, private manifests, k6 summaries and paired evidence are in `runs/ex03-words-02`. The first attempt's k6 summary destination was missing. The complete rerun created private summary directories before either arm.

## Correctness handoff performance retest

On the same Ryzen host and two pinned cores, three fresh processes per arm served ten warm requests per workload. These are median loopback HTTP times on release `d30e6701` and the pinned FHIRsmith reference checkout. All 270 warm requests returned HTTP 200. Expansion rows matched in full and in order, and every nested batch result matched. The reference omits the optional total on truncated pages. [Raw requests, response digests and timings](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/three-arm/samples.jsonl)

| LOINC 2.83 workload | Rust | FHIRsmith SQLite-v2 | FHIRsmith built-in |
| --- | ---: | ---: | ---: |
| Offset 200,000, count 50 | 6.33 ms | 15.67 ms | 893.12 ms |
| Uzbek supplement, filter `qon`, count 10 | 21.44 ms | 78.03 ms | 58.73 ms |
| Batch validation of 301 active codes | 6.43 ms | 29.01 ms | 24.98 ms |

A separate admission-control burst on that Rust configuration used two workers and two queue slots. Across three simultaneous 24-request bursts, 15 requests succeeded and 57 returned HTTP 503. Those responses are excluded from the serial warm medians above. [Burst samples](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/three-arm/samples.jsonl)

After correcting accent-folded SNOMED fallback membership, both index paths agreed on the three complete identity sets in the handoff. On the intermediate release `d30e6701`, the randomized 50-client EX03 fallback completed 3.05 requests/s at 30.0 s p95 with 9 HTTP failures in 146 iterations and 18 failed checks. Indexed search completed 231.0 requests/s at 369 ms p95, with zero HTTP failures or failed checks in 7,015 iterations. [Per-arm results](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/ex03-final/report.json) · [Full membership check](../../../.agent-scratch/fhirsmith-next/runs/sct-text-membership/comparison.json)

On `6fbb20e7`, a bounded cache shares complete, unrestricted fallback rankings across readers of the same immutable SNOMED edition. An identical concurrent query shares the computation. The cache holds up to 64 rankings and 4 MiB per edition, retaining only IDs, query text and language. In a six-query control the 127,281 retained IDs occupied 509,124 bytes before key and allocation overhead. For the 100-row `a` page, the first fallback request took 2,859 ms and the median of three repeats was 7.53 ms. For `infection` the corresponding times were 103 ms and 5.00 ms. Every checked row, offset, total and count-only result matched the corresponding uncached response. [Cold and warm samples](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-release/cold-warm.json)

| Corrected EX03, 50 clients | Throughput | p95 | HTTP failures | Failed checks |
| --- | ---: | ---: | ---: | ---: |
| Fallback with ranked-result cache | 14.42 requests/s | 8.14 s | 0 / 504 | 0 / 1,008 |
| Matching word index | 289.22 requests/s | 279 ms | 0 / 8,744 | 0 / 17,488 |

Both arms used the published randomized EX03 script, the same executable, and International 20260701. The cold fallback still scans designations on new searches. The indexed arm keeps its own relevance order. [Benchmark results](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-release/ex03/report.json)

## Inline list and hierarchy intersections

Each POST supplies an anonymous ValueSet with two contained definitions. One selects SNOMED clinical findings from International 20250201. The other lists 30 codes, each with an authored display. The list changes on every request within each release and process. Controls cover both import orders, ordinary offsets, count-only and past-end pages, an absent code with a warning, and an exclusive descendant filter. Compilation, HTTP, row projection, and serialization are included.

| R4 import order | First request, control → planner | Warm requests, control → planner |
| --- | ---: | ---: |
| Hierarchy, then list | 225.85 → 6.66 ms | 172.60 → 0.84 ms |
| List, then hierarchy | 33.40 → 5.33 ms | 2.12 → 0.84 ms |

These are medians from one keep-alive client with two workers. Each arm and import order used three fresh processes with a shared OS file cache. Each first request asked for five rows at offset three. Each warm cell contains 21 observations across page shapes. The control used the same source with the planner dispatch disabled. The runner checked the expected ordered codes and total, then compared the complete JSON for all 96 R4/R5 request pairs after removing the generated expansion identifier and timestamp. [Raw samples](../../../.agent-scratch/fhirsmith-next/runs/ad-hoc-planner-7qBMsJ/final-paired/samples.json) · [Rust suite](../../../.agent-scratch/fhirsmith-next/runs/ad-hoc-planner-7qBMsJ/final-tests.log)

Run `python3 tools/benchmark_inline_intersection.py BASELINE CANDIDATE SCT_EDITION NEW_OUTPUT_DIRECTORY` under the shared measurement lock. The measured control and candidate SHA-256 prefixes are `765080d95e3f` and `5bc079ecb7a5`. The runner read v5 edition tables and is removed (`git show 6920050:tools/benchmark_inline_intersection.py`).
