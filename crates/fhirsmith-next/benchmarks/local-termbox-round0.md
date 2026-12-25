# Local Rust and TermBox Round 0 comparison

<!-- equal-resources:start -->
## Same hardware and RAM policy

Rust and local TermBox ran on the same Ryzen 5 3600 host, one benchmark stack at a time. The client sent 50 concurrent users’ requests with the original Round 0 k6 scripts and full published input pools. Each cell lasted 30 seconds. The table shows a single measured pass at this concurrency. The lower p95 identifies the faster observed response. Full-pool timings include failures and differences in returned content. See the checked-input comparisons below for cases where the two systems answered the same question.

| Resource | Rust | Local TermBox including PostgreSQL |
|---|---|---|
| CPU | Logical CPUs 0–2 and 6–8, three physical cores | The application and PostgreSQL share those same six logical CPUs combined |
| Memory | No service or ancestor hard cap | No application, PostgreSQL or ancestor hard cap |
| Disk | Native SQLite files and package inputs on encrypted ext4 on the host NVMe | PostgreSQL data volume and package inputs on the same filesystem and NVMe |

Host memory was 62.7 GiB, with swap disabled. The k6 client used CPUs 3–5 and 9–11. Both services could use the host page cache. Other host processes could still consume resources. There was no per-stack disk bandwidth or IOPS allocation. Docker ran the TermBox services, and Rust ran in its own systemd user service. Both used localhost HTTP. The primary full-pool and fixed-request runs used these resource settings. The two-code supplement fixture and the initial deployment measurements describe their settings separately.

Across the official cells, the highest sampled cgroup memory charges were **1.45 GiB for Rust** and **11.19 GiB for TermBox and PostgreSQL combined**. PostgreSQL and Java were summed at each observation. The minimum available RAM on the host was 23.8 GiB. Samples are five seconds apart and include cache pages charged to the service. They can miss brief peaks and exclude warm file pages charged to other cgroups. These figures describe the observed workload. The JVM maximum heap was 47.06 GiB in this run, compared with 15.00 GiB under its usual Compose configuration. [Java and database settings](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/termbox-first-resource-audit.json) · [Rust resource scope](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/rust-block-resource-audit.json)

### Published workload at 50 clients

Rust had the lower raw p95 in all 20 families. Fourteen families had zero failed upstream assertions on both engines. LK03, EX02, EX04, EX05, CM01 and CM02 had failures on one or both. Both engines passed every one of the 20 known-input preflights. The timed cells recorded 6,300,119 Rust iterations and 1,694,404 TermBox iterations. The generator draws from the same pool in each arm and starts the next request as the previous one completes. The check columns give failed upstream assertions divided by all assertions. They can include several assertions per request. Neither a successful preflight nor a 0% assertion failure rate checks all result fields.

| Case | Request family | Rust p50 ms | TermBox p50 ms | Rust p95 ms | TermBox p95 ms | Lower p95 | Rust failed checks | TermBox failed checks |
|---|---|---:|---:|---:|---:|---|---:|---:|
| FS01 | Catalog search | 2.80 | 13.67 | 11.90 | 27.44 | Rust | 0% | 0% |
| LK01 | SNOMED lookup | 8.79 | 11.45 | 11.66 | 14.51 | Rust | 0% | 0% |
| LK02 | LOINC lookup | 10.29 | 11.91 | 13.73 | 14.48 | Rust | 0% | 0% |
| LK03 | Package code lookup | 1.15 | 10.85 | 4.12 | 13.28 | Rust | 14.33% | 0% |
| LK04 | RxNorm lookup | 4.44 | 11.03 | 6.27 | 14.31 | Rust | 0% | 0% |
| LK05 | Unknown-code lookup | 1.30 | 11.31 | 3.29 | 15.38 | Rust | 0% | 0% |
| VC01 | SNOMED validation | 6.56 | 13.18 | 8.90 | 15.19 | Rust | 0% | 0% |
| VC02 | Code and display validation | 7.01 | 12.73 | 9.43 | 14.98 | Rust | 0% | 0% |
| VC03 | Hierarchy membership | 7.76 | 16.05 | 10.17 | 17.78 | Rust | 0% | 0% |
| EX01 | Paged SNOMED hierarchy | 30.09 | 392.47 | 37.25 | 444.58 | Rust | 0% | 0% |
| EX02 | SNOMED hierarchy filters | 9.51 | 88.52 | 14.81 | 129.44 | Rust | 0.13% | 0.13% |
| EX03 | SNOMED text | 46.80 | 328.50 | 60.37 | 525.64 | Rust | 0% | 0% |
| EX04 | VSAC listed expansion | 445.12 | 611.39 | 593.73 | 989.91 | Rust | 0.26% | 0.27% |
| EX05 | SNOMED property filters | 8.95 | 85.96 | 12.14 | 113.76 | Rust | 0.21% | 0.24% |
| EX06 | RxNorm property filters | 25.70 | 106.08 | 37.09 | 150.70 | Rust | 0% | 0% |
| EX07 | Multisystem text | 105.80 | 199.36 | 132.34 | 587.45 | Rust | 0% | 0% |
| EX08 | SNOMED structure and text | 29.18 | 96.22 | 41.76 | 114.26 | Rust | 0% | 0% |
| SS01 | SNOMED subsumption | 2.08 | 11.15 | 3.55 | 12.35 | Rust | 0% | 0% |
| CM01 | SNOMED replaced-by map | 1.41 | 6.68 | 3.58 | 7.77 | Rust | 1.31% | 1.32% |
| CM02 | Package maps | 1.10 | 6.37 | 3.59 | 7.13 | Rust | 8.37% | 0% |

The same native editions were available on both stacks. Rust used the current 85-definition NLM fixture, while TermBox used its installed historical VSAC catalog. That difference affects FS01 and EX04. The original LK03 row includes 40 pool entries for two CodeSystems missing from the Rust catalog. With both editions loaded from the current NLM API, Rust served the entire pool and measured 4.22 ms p95. [Follow-up and coverage](#package-code-lookup-coverage). TermBox and Rust often returned different code pages for text searches and different default property sets for lookups. [Raw cells including p99 and throughput](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/results/equal/) · [CPU, memory and I/O samples](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/resource-samples.ndjson) · [Original scripts and binary checksums](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/provenance.json)

### Package code lookup coverage

LK03 queries 279 distinct system/code/version triples across 15 system/version pairs. Replaying every triple against the timed Rust binary and original manifest yielded 239 HTTP 200s and 40 HTTP 404s. All 40 reported an unknown code system or edition. Twenty requested Source of Payment Typology (SOPT) 9.2 and twenty requested CDC NHSN 2023-04. All 239 lookups in the other 13 system/version pairs succeeded. Thus the reported 14.33% error rate applies to the package lookup family. [Entire before/after pool](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/lk03-coverage/comparison.json)

The generated NLM fixture supplied 85 ValueSets and zero CodeSystems. The historical package on TermBox supplied four CodeSystems along with its ValueSets. As a diagnostic, adding only the two historical CodeSystem resources to the Rust benchmark brought coverage to 279/279. Independently, NLM's live API returned the same two business versions as complete CodeSystems, with 167 and 658 concepts respectively. The same Rust binary loaded the two current API responses using its regular manifest loader. All 279 queries succeeded, all 40 previously missing queries returned the source code, version and display, and the checked fields stayed the same for the other 239. [Live NLM receipts](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/lk03-coverage/nlm-receipt.json) · [Current-source replay](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/lk03-coverage/current-nlm-rerun/pool-responses.json)

| Published LK03 at 50 clients | HTTP p95 ms | Requests | HTTP errors | Failed assertions |
|---|---:|---:|---:|---:|
| Rust with the original fixture | 4.12 | 872,386 | 14.33% | 249,952 |
| Rust with the two current NLM CodeSystems added | 4.22 | 857,143 | 0% | 0 |
| Local TermBox from the original equal-resource run | 13.28 | 132,263 | 0% | 0 |

The follow-up ran the unchanged 30-second upstream script with the original resource limits, isolated stack, binary, cache settings and client affinity. It was a separate warm run of LK03. The original 20-family table preserves the measurements from that earlier run. [Corrected Rust timing](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/lk03-coverage/current-nlm-rerun/results/equal/rust/benchmark/LK03_vus50.json)

The data-source gap also affects requests outside this pool. Direct probes found that the same benchmark catalog was missing CDC Race & Ethnicity (CDCREC) and Healthcare Service Location (HSLOC), the two other CodeSystems in the historical package. The installed current ValueSets `RaceValueSet` and `RaceCategoryExcludingNulls` both returned 422, identifying CDCREC as the missing dependency. A control loaded the existing complete CDCREC 1.3 edition and the NLM-sourced HSLOC 2022 edition. Both lookups then succeeded, and the two unpinned race ValueSets expanded with totals of 1,279 and 5 respectively. The current NLM CDCREC 1.4 read declares `content=fragment` and supplied one concept. HSLOC 2022 was complete with 225. An installation that needs full hierarchy operations must track content completeness as well as business version. The adapter used for the original timing imported ValueSets only. The updated standalone adapter also packages CodeSystem editions and reports each direct CodeSystem dependency. The current benchmark profile verifies the resulting manifest with 279 source-checked lookups and the two race expansions before timing. Its package uses 85 selected NLM ValueSets and four NLM CodeSystems. [Corrected package](../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/receipt.json) · [HTTP acceptance ledger](../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/matrix/catalog-preflight.json) · [Dependency controls](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/lk03-coverage/other-coverage.json) · [Standalone adapter](../tools/vsac_source.py) · [NLM's CodeSystem content limits](https://www.nlm.nih.gov/vsac/support/usingvsac/vsacfhirapi.html)

### Fixed requests with checked answers

Rust had lower p95 in both rounds for **15 of the 16** families with matching positive answers. Catalog search (FS01) split the two rounds. The initial qualification sent 867 distinct original requests to both servers. On 381 of those both returned a positive answer matching the checked fields. The timing inputs below distinguish these from expected negatives and pages whose contents differed.

The Rust block ran with both TermBox services stopped. The TermBox block ran its application and PostgreSQL together after Rust had exited. At 50 clients, both arms replayed the same fixed sequence twice. Each original-family cell had 128 warm-ups and 512 measured requests per arm per round. The sequence retains each chosen wire’s literal multiplicity within the selected sample. Percentiles include witness failures. The pairs below give the two measured p95s, with the lower value indicating faster responses. [Frozen requests and qualification rules](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/MATCHED-SUBSETS.md) · [Schedules and per-round measurements](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/witnessed/)

#### Matching positive answers

| Request family | Wires | Rust p95 R1 / R2, ms | Local TermBox p95 R1 / R2, ms | Lower p95 both rounds | Witness failures Rust / TermBox |
|---|---:|---:|---:|---|---:|
| FS01 · Catalog search | 20 | 13.60 / 11.09 | 12.55 / 11.89 | Split | 0 / 0 |
| LK01 · SNOMED lookup | 32 | 9.89 / 9.84 | 14.65 / 14.12 | Rust | 0 / 0 |
| LK02 · LOINC lookup | 32 | 13.49 / 12.21 | 14.85 / 14.93 | Rust | 0 / 0 |
| LK03 · Package lookup | 26 | 10.60 / 11.32 | 14.50 / 14.42 | Rust | 0 / 0 |
| LK04 · RxNorm lookup | 26 | 11.60 / 10.19 | 13.79 / 14.31 | Rust | 0 / 0 |
| VC01 · Code validation | 32 | 9.99 / 9.46 | 24.83 / 15.35 | Rust | 0 / 0 |
| VC02 · Code and display | 32 | 10.18 / 8.18 | 16.72 / 15.49 | Rust | 0 / 0 |
| VC03 · Hierarchy membership | 32 | 9.20 / 9.67 | 21.21 / 18.07 | Rust | 0 / 0 |
| EX01 · Paged hierarchy | 5 | 13.15 / 13.42 | 112.31 / 117.23 | Rust | 0 / 0 |
| EX02 · Hierarchy filters | 10 | 9.93 / 11.04 | 68.77 / 67.39 | Rust | 0 / 0 |
| EX05 · SNOMED property filters | 19 | 9.78 / 10.88 | 64.26 / 65.51 | Rust | 0 / 0 |
| EX06 · RxNorm property filters | 1 | 19.86 / 18.98 | 39.31 / 41.00 | Rust | 0 / 0 |
| EX08 · Combined filters | 28 | 25.14 / 24.69 | 90.46 / 98.28 | Rust | 0 / 0 |
| SS01 · Subsumption | 26 | 8.17 / 9.94 | 16.37 / 16.69 | Rust | 0 / 0 |
| CM01 · SNOMED replacement | 29 | 13.62 / 13.83 | 52.48 / 25.10 | Rust | 0 / 0 |
| CM02 · Package translation | 31 | 14.50 / 16.35 | 31.95 / 16.57 | Rust | 0 / 0 |

Lookup agreement checks the returned display for the requested identity. Catalog search checks ordered resource identities and total. Expansion agreement checks all ordered system/code pairs and excludes conflicting numeric totals. Additional properties, resource representations and member displays can still differ.

#### Expected negative results

| Request family | Wires | Rust p95 R1 / R2, ms | Local TermBox p95 R1 / R2, ms | Lower p95 both rounds | Witness failures Rust / TermBox |
|---|---:|---:|---:|---|---:|
| LK05 · Unknown SNOMED code | 32 | 8.39 / 7.00 | 15.51 / 37.54 | Rust | 0 / 0 |
| SS01 · Subsumption | 5 | 9.13 / 10.78 | 18.95 / 16.40 | Rust | 0 / 0 |

#### Equally sized pages with different membership or order

| Request family | Wires | Rust p95 R1 / R2, ms | Local TermBox p95 R1 / R2, ms | Lower p95 both rounds | Witness failures Rust / TermBox |
|---|---:|---:|---:|---|---:|
| EX01 · Paged hierarchy | 104 | 57.28 / 52.45 | 634.06 / 651.79 | Rust | 0 / 0 |
| EX02 · Hierarchy filters | 23 | 22.65 / 19.50 | 170.61 / 156.33 | Rust | 0 / 0 |
| EX03 · SNOMED text | 58 | 63.12 / 55.42 | 550.35 / 529.70 | Rust | 0 / 12 |
| EX04 · VSAC lists | 53 | 555.05 / 554.82 | 781.00 / 824.02 | Rust | 0 / 0 |
| EX05 · SNOMED property filters | 15 | 19.02 / 19.16 | 170.94 / 165.92 | Rust | 0 / 0 |
| EX06 · RxNorm property filters | 31 | 31.71 / 31.27 | 144.85 / 252.33 | Rust | 0 / 0 |
| EX07 · Multisystem text | 53 | 122.80 / 126.26 | 153.72 / 143.23 | Rust | 0 / 0 |
| EX08 · Combined filters | 29 | 57.21 / 56.50 | 110.48 / 113.87 | Rust | 0 / 0 |
| FS01 · Catalog search | 5 | 44.46 / 34.27 | 18.76 / 15.72 | TermBox | 0 / 0 |

These page timings measure the cost of returning equal numbers of rows. Among the original-wire probes, EX03 and EX07 had no matching nonempty ordered page. EX04’s only matching ordered page was empty.

Nine supplied-definition probes have matching complete code membership. On two, the TermBox completeness check used the authored list size as an upper bound, while Rust returned every code in its reported numeric total at a permitted count. The FS01 control uses twelve canonical/version reads with `_count=0`. Both servers return total one and zero resource rows. Each adapted cell used 64 warm-ups and 256 measured requests per round per arm. [Current-source verification](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/catalog/current-matched-v2.ndjson) · [Adapted schedules and per-round measurements](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/witnessed-current/)

#### Current-source controls

| Request family | Wires | Rust p95 R1 / R2, ms | Local TermBox p95 R1 / R2, ms | Lower p95 both rounds | Witness failures Rust / TermBox |
|---|---:|---:|---:|---|---:|
| EX04-current-inline · Current VSAC definition supplied inline | 9 | 637.55 / 598.20 | 6,308.59 / 6,589.85 | Rust | 0 / 84 |
| FS01-current · Current canonical and version, count only | 12 | 9.09 / 5.45 | 7.66 / 8.63 | Split | 0 / 0 |

The 27 original-wire groups checked **27,648 responses per arm**. Rust failed 0 witnesses and local TermBox failed 12. The two adapted groups checked **1,024 per arm**, with 0 Rust and 84 TermBox witness failures. Under load, each witness checks its own server’s status, operation decision or observed page count, offset, available total and end rows as applicable. The full qualification compared the complete returned windows.

All 512 timed current-inline POSTs reached TermBox without an HTTP error, and 84 differed from its own saved witness (42 in each round). A fresh serial replay compared every returned row of all nine requests to the frozen TermBox responses. All nine had identical row multisets including displays. Losartan changed both end codes, and troponin changed four interior positions. The timed counters did not retain which field changed on each individual response. Count this cell as latency for the submitted traffic, with verified membership on the serial controls and unresolved per-response differences under load. [Nine-wire diagnosis and response bodies](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/witnessed-resources/fresh-ex04-probe/cases.json)

### What local TermBox could do with supplements

In an isolated two-code test using the same installed supplement in both R5 endpoints, both servers supplied the Uzbek designation through `$lookup`. One-client p95 was **0.45 ms Rust and 5.34 ms TermBox**. At eight clients it was **2.97 ms and 11.79 ms**, respectively. The tiny fixture used a separate CPU allocation and its own standard deployment settings. Six expansion requests using words found only in the supplement returned the expected concept on Rust and an empty page on this TermBox build. The Uzbek display was accepted by Rust during validation and rejected by TermBox. These observations qualify installed-supplement lookup for direct timing. [Requests, returned values and all supplement timings](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/supplements/REPORT.md)

### Reproducing the comparison

The [official run driver](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/run.py) records CPU affinity, memory controls, k6 and binary hashes. The [original source and binary hashes](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/provenance.json) include the pinned upstream commit `78bdffa769e21ac5d654f5dad412d1becf9d7e57`. The temporary [Compose override](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/unlimited.compose.yaml) removes the application RAM limit. Start TermBox with its existing database and verify working lookups before warm-up. Stop both services for the isolated Rust block. The scripts use the published Round 0 k6 inputs, and the host file cache stays warm. The driver verified the original application limit and stopped both TermBox services at completion. Other system services and the load client shared the host. Subsequent same-wire comparisons use [the checked replay driver](../tools/measure/time_qualified_wires.py) with `--arm rust` and `--arm termbox` on separately running stacks. [Qualification rules](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/MATCHED-SUBSETS.md) · [Per-arm replay commands and inputs](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/equal-resources/witness.py)

<!-- equal-resources:end -->

<details>
<summary>Initial deployment settings, secondary timings, and catalog details</summary>

<!-- as-config:start -->
## Local deployments as configured

On the original 50-client workload, Rust recorded a lower HTTP p95 in **12 of 12 completed paired cases**. Cases with neither arm measured are omitted from this supplementary table. An em dash denotes an unmeasured arm. The run stopped early to prioritize the equal-resource comparison. The fastest response can be a catalog miss. The last two columns count upstream assertion failures, and the fixed-request replay checks answers on the same inputs.

On November 19, 2026, both deployments used the same host and NVMe storage. Each server stack had three physical cores and their six logical CPUs available. The k6 client used separate cores. The TermBox application container had a 20 GiB limit. Host memory was available to PostgreSQL and Rust without a separate cap. Services could remain resident between cells. Rust used the shared-concept-name candidate with answer reuse and expansion ordering off. Both stacks loaded International SNOMED CT July 2026, RxNorm 03022026 and LOINC 2.82. The package catalogs differed. The local TermBox metadata identifies build 0.10.1-SNAPSHOT+9fb97ee and FHIR 5.0.0. Rust received R4 requests. [Resource limits and hardware topology](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/resources-as-config.json) · [Rust launch and cache settings](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/rust-process-info.json) · [Manifest](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/matched-native.json) · [TermBox metadata](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/termbox-metadata.json)

### Original Round 0 workload

All 20 upstream preflight cases passed on both systems. Each measured cell used 50 k6 virtual users for 30 seconds after server warm-up. The published scripts chose requests and page sizes as written. The table reports one p95 per deployment, in milliseconds. Lower is faster. Failure rates use the number of upstream assertions as the denominator. A single request can fail multiple assertions. [Raw k6 results](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/results/local/) · [Rust preflight](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/rust-preflight.log) · [TermBox preflight](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/termbox-preflight.log)

| Case | Operation | Rust p95 ms | Local TermBox p95 ms | Lower p95 | Rust failed checks | TermBox failed checks |
|---|---|---:|---:|---|---:|---:|
| FS01 | Catalog search | 11.86 | 29.60 | Rust | 0 | 0 |
| LK01 | SNOMED lookup | 11.92 | 13.06 | Rust | 0 | 0 |
| LK02 | LOINC lookup | 12.57 | 16.74 | Rust | 0 | 0 |
| LK03 | Package code lookup | 4.22 | 12.48 | Rust | 244,456 (14.363%) | 0 |
| LK04 | RxNorm lookup | 5.75 | 14.62 | Rust | 0 | 0 |
| LK05 | Unknown-code lookup | 3.42 | 14.78 | Rust | 0 | 0 |
| VC01 | SNOMED validation | 7.48 | 15.25 | Rust | 0 | 0 |
| VC02 | Code and display validation | 9.13 | 17.09 | Rust | 0 | 0 |
| EX03 | SNOMED text | 58.61 | 587.97 | Rust | 0 | 0 |
| EX04 | VSAC listed expansions | 600.07 | 895.11 | Rust | 24 (0.248%) | 16 (0.212%) |
| EX07 | Multisystem text | 131.61 | 400.21 | Rust | 0 | 0 |
| EX08 | Combined SNOMED filters | 42.65 | 120.68 | Rust | 0 | 0 |

The LK03 mix includes exact-version lookups that this Rust catalog cannot answer. Five of 33 sampled LK03 wires returned Rust 404 / TermBox 200, including SOPT 9.2 and CDC NHSN 2023-04. For EX02, EX04–EX08 the upstream script checks that the page contains at least one code. Empty pages can be source-supported. For CM01, six shared negative answers in the all-input archive failed the requested positive mapping check. The installed July 2026 SNOMED edition has no active REPLACED BY association for those six inputs. The same source also supports the agreed `not-subsumed` answer on two reciprocal SS01 queries whose pool labels expect an ancestor relationship. [Decision-by-decision source probes](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/matched-source-controls.json)

### Same requests and checked answers

The fresh qualification sent **867 distinct requests** to both services, retaining method, exact POST bytes, encoding, counts and offsets. Of these, **802** agreed on an operation outcome or returned the requested offset and equally many page rows. **422** also agreed on the fields checked for that operation. These comprise **381 positives, 37 expected negatives and four empty pages**. All four empty pages came from workloads that expected nonempty results. Among the other 380, 329 windows had different page members, 42 had the same members in a different order, and nine differed on other fields. Historical results cover the complete 28,697-wire published corpus on earlier configurations. [All 20 case denominators and grading rules](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/MATCHED-SUBSETS.md) · [Fresh sample with raw body paths](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/live-all-with-witness.ndjson)

For expansions, a checked positive means the entire returned sequence of system/code pairs agrees, with no contradictory numeric totals. For lookup, it means both products returned a nonempty identical display for the queried identity. Individual accompanying properties and designations can differ. For FS01, it means matching ordered canonical/version identities and total. The 20 agreeing positive FS01 windows contained different full resource JSON on every one. All 32 LOINC lookups agreed on display. Median responses contained 21 properties and eight designations on Rust versus one property and eleven designations on TermBox. [Returned lookup fields](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/matched-lookup-fields.json) · [Sample by family](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/matched-family-summary.csv)

Each fixed-request timing cell below ran twice at 50 clients with the same exact input schedule on both servers. Each round included 128 warm-up requests and at least 512 measured requests per arm. The scheduler cycles each selected wire by its **literal original multiplicity within the selected sample**. These timings describe the selected inputs. They do not reweight that sample to reproduce the full 28,697-wire population. Each number is a round-specific HTTP p95 in milliseconds, with arm order reversed between rounds. Witness checks include response type and the primary decision or page count, offset, reported total and first and last row. Measured distributions retain requests that failed a witness. [Fixed schedules, per-arm witnesses and results](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/qualified-timing/)

Of the 16 families with positive matching answers, Rust had the lower p95 in both rounds for **11**, local TermBox for **3** (LOINC lookup, catalog search and SNOMED translation), and the rounds split for **2** (SNOMED lookup and package translation). Rust had the lower p95 in both rounds of all eight equally sized expansion comparisons where the windows differed. Local TermBox had the lower p95 on the equally sized catalog pages. Across 27,648 measured responses per arm, all Rust witnesses matched. Local TermBox had 16 witness changes, all in SNOMED text search.

#### Matching positive answers

| Case | Distinct wires | Rust p95 R1 / R2 | Local TermBox p95 R1 / R2 | Lower p95 across rounds | Rust failed witnesses / checked | TermBox failed witnesses / checked |
|---|---:|---:|---:|---|---:|---:|
| CM01 | 29 | 13.03 / 12.67 | 11.28 / 12.40 | TermBox | 0 / 1,024 | 0 / 1,024 |
| CM02 | 31 | 10.18 / 16.21 | 10.93 / 10.32 | Split | 0 / 1,024 | 0 / 1,024 |
| EX01 | 5 | 13.94 / 22.03 | 105.18 / 106.14 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX02 | 10 | 10.36 / 15.57 | 66.14 / 67.92 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX05 | 19 | 12.88 / 12.74 | 76.32 / 78.09 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX06 | 1 | 16.32 / 16.64 | 43.46 / 39.04 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX08 | 28 | 24.98 / 28.50 | 92.12 / 93.35 | Rust | 0 / 1,024 | 0 / 1,024 |
| FS01 | 20 | 13.87 / 15.95 | 12.42 / 12.78 | TermBox | 0 / 1,024 | 0 / 1,024 |
| LK01 | 32 | 12.53 / 14.04 | 13.36 / 12.87 | Split | 0 / 1,024 | 0 / 1,024 |
| LK02 | 32 | 14.79 / 17.14 | 13.90 / 15.35 | TermBox | 0 / 1,024 | 0 / 1,024 |
| LK03 | 26 | 10.79 / 10.99 | 14.82 / 11.61 | Rust | 0 / 1,024 | 0 / 1,024 |
| LK04 | 26 | 10.44 / 11.28 | 11.10 / 11.74 | Rust | 0 / 1,024 | 0 / 1,024 |
| SS01 | 26 | 8.93 / 8.64 | 12.78 / 12.36 | Rust | 0 / 1,024 | 0 / 1,024 |
| VC01 | 32 | 10.55 / 8.57 | 14.61 / 14.37 | Rust | 0 / 1,024 | 0 / 1,024 |
| VC02 | 32 | 10.20 / 11.20 | 14.23 / 14.45 | Rust | 0 / 1,024 | 0 / 1,024 |
| VC03 | 32 | 10.46 / 14.12 | 17.80 / 17.53 | Rust | 0 / 1,024 | 0 / 1,024 |

#### Expected negatives

| Case | Distinct wires | Rust p95 R1 / R2 | Local TermBox p95 R1 / R2 | Lower p95 across rounds | Rust failed witnesses / checked | TermBox failed witnesses / checked |
|---|---:|---:|---:|---|---:|---:|
| LK05 | 32 | 12.51 / 9.62 | 12.74 / 12.27 | Rust | 0 / 1,024 | 0 / 1,024 |
| SS01 | 5 | 9.10 / 7.57 | 13.14 / 19.51 | Rust | 0 / 1,024 | 0 / 1,024 |

#### Same-sized pages with different answers

| Case | Distinct wires | Rust p95 R1 / R2 | Local TermBox p95 R1 / R2 | Lower p95 across rounds | Rust failed witnesses / checked | TermBox failed witnesses / checked |
|---|---:|---:|---:|---|---:|---:|
| EX01 | 104 | 57.17 / 68.96 | 473.65 / 450.77 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX02 | 23 | 20.83 / 19.21 | 168.61 / 153.03 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX03 | 58 | 60.07 / 54.85 | 538.38 / 566.78 | Rust | 0 / 1,024 | 16 / 1,024 |
| EX04 | 53 | 548.26 / 554.31 | 795.31 / 809.28 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX05 | 15 | 20.67 / 27.24 | 167.43 / 164.88 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX06 | 31 | 27.39 / 28.12 | 265.91 / 145.58 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX07 | 53 | 122.02 / 121.27 | 156.95 / 151.15 | Rust | 0 / 1,024 | 0 / 1,024 |
| EX08 | 29 | 64.44 / 57.59 | 156.06 / 114.99 | Rust | 0 / 1,024 | 0 / 1,024 |
| FS01 | 5 | 41.44 / 40.69 | 15.81 / 15.79 | TermBox | 0 / 1,024 | 0 / 1,024 |

EX03 had 58 same-sized pages in 65 probes, including one with the same members reordered. EX07 had 53 in 64. Neither yielded a single identical nonempty ordered page. EX08 had 28 identical positive pages in 64, 20 differently ordered windows and nine further windows with different membership at the same size. Different pages leave retrieval quality open. An endpoint can return different fields on repeated requests. Counts above show how often this happened under load.

### Catalog and supplement controls

The Rust VSAC fixture is an 85-definition NLM API snapshot. Only 15 of the 478 VSAC canonicals requested by FS01 are in that fixture. On original canonical reads for those 15, 12 versions agree. Rust served authored compose definitions while TermBox usually returned a stored expansion and a differently represented compose. For the ten EX04 ValueSets, four canonical versions differed, including CommonLOINCLabCodes (Rust 20260403, TermBox 20241009). Equal-size original GET pages were found in 54 of 64 probes, and their only ordered match was empty. On a separate inline control with the same current migraine definition, the two systems agreed on all 2,115 code identities when the whole set was requested. The first 10 and first 100 rows still differed. [FS01 inventory](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/catalog/fs-inventory.json) · [Saved VSAC answers and inline controls](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/catalog/)

Nine filtered POSTs supplying identical current NLM definitions yielded the complete same system/code multiset. Seven were frozen for timing. Five had display differences and two differed only in order among the returned member objects. On two subsequently qualified inputs, the authored list exceeded Rust’s 10,000 maximum requested count. TermBox was probed at the source-list upper bound. Rust returned its exact reported total at a permitted count, and the entire code multisets matched. The two later controls carry no timing in this table. Twelve separate FS01 GETs using the same canonical/version and `_count=0` returned exactly one match and zero resource rows on both systems. This control measures catalog counting only. [21 current-source wires and their grades](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/catalog/current-matched-v2.ndjson) · [Source-bound checks](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/catalog/additional.py)

#### Adapted same-source workloads

The two-round measurements below used 50 clients, the same per-arm schedules, 64 warm-up requests, and 256 measured requests per arm per round. These adapted operations complement the original EX04 GET and FS01 resource retrieval. [Raw timings and frozen inputs](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/qualified-current/)

| Adapted workload | Distinct wires | Rust p95 R1 / R2 ms | Local TermBox p95 R1 / R2 ms | Lower p95 across rounds | Rust failed witnesses / checked | TermBox failed witnesses / checked |
|---|---:|---:|---:|---|---:|---:|
| Current VSAC inline expansion, same complete members | 7 | 233.22 / 195.88 | 1868.71 / 1627.65 | Rust | 0 / 512 | 0 / 512 |
| Current FS01 canonical/version count | 12 | 4.11 / 8.92 | 7.26 / 7.99 | Split | 0 / 512 | 0 / 512 |

In an isolated R5 comparison using the identical two-code package, both servers found the installed Uzbek lookup display. Checked p95 was **0.45 ms Rust / 5.34 ms TermBox** at one client and **2.97 / 11.79 ms** at eight clients, over 288 measured responses per cell. Filtering by an English or Uzbek name available solely through the supplement returned the expected code on Rust and an empty page on TermBox in all six tested combinations. Validating the added Uzbek display returned true on Rust and false on TermBox. These results provide a local timing comparison for successful supplemented lookup. The sampled supplement search and validation cases have a functional difference. [Installed sources, answers and timing protocol](../../.agent-scratch/fhirsmith-next/runs/local-termbox-round0/supplements/REPORT.md)

<!-- as-config:end -->

</details>
