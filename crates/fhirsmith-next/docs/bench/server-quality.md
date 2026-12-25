# Rust server refactor and traffic probes

The comparison starts at `2e261801`. The locally rebuilt release server has the same SHA-256 as gate `t270b`. The run directory is `../.agent-scratch/fhirsmith-next/runs/server-quality-2e26180/` relative to the checkout. Commands below use `D` for that directory. The existing fuzz harness edits are present in both comparisons.

## What changed

- Batch validation checks top-level `tx-resource` entries lazily once per batch. A refusal still belongs to each well-formed entry. Empty batches and malformed envelopes retain their own handling. A validation entry consumes its temporary view and borrows the original nested parameters when there is nothing to merge.
- Expansion property selection now has its own module. The request supplies first-occurrence selector ranks. A change of bound view, system or version resets the edition's property order and URI cache. Stored declarations stay specific to each member.
- The HTTP dispatcher passes a parameter indexing policy to the catalog. It keeps the execution payload intact when an operation ignores an inline `codeSystem`.
- Validation emits diagnostics in named stages. Version issues that must follow membership checks and display issues that precede status checks retain explicit ordering. The fallback language for a value set needs only a language parameter.
- A single-edition page can align the reader's facts directly to the codes on that page. This removes the second map keyed by system, version and code. The first code map and SQLite projection remain in place. Mixed pages still use full keys.

## Scope of the traffic comparison

The [December 11 discussion](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/with/649455616) covers 04:10–10:30 UTC. The [end-to-end report](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/649380663) covers 531,369 requests. The [upstream report](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/649385455) covers 529,414 requests sent to a backend. Upstream time includes waiting for a handler and excludes the client upload. Expansions were 3.3% of those requests and 20.0% of summed upstream time. CodeSystem validation alone accounted for 46.5% of requests and 29.9% of that time.

The [load analysis](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/649385930) found interference during expensive expansions. The [slow-request review](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/649386555) and [lookup breakdown](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/649389090) identify examples. I checked the GET queries against the local capture. No production session IDs, client headers or IPs are needed to run the probes.

The short ECL refinement by itself took 11 ms in the capture. The nine slow queries incorporated inequalities and set operations, sometimes with multiple roots, and requested either a total or up to 40 results. The two union text searches come from the [December 9 incident](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/648683185). Their page size of 25 is an assumption.

### Reconstructing the large upload

The [slow upload](https://chat.fhir.org/#narrow/channel/662115-fhir.2Fops/topic/tx.20traffic.20logs/near/649381974) and the LOINC laboratory case are separate requests. The former took about 45.5 seconds at nginx and 3.6 seconds in the JS handler. The longest Taiwan laboratory call had only 909 bytes at nginx and relied on previously cached resources.

The medication names match these three resources in `us.nlm.vsac#0.19.0`. The parent references the two children. Their stored expansions use RxNorm 05062024.

| Value set | OID suffix after 2.16.840.1 | File bytes | Expansion size |
|---|---|---:|---:|
| MedicationClinicalDrug | 113762.1.4.1010.4 | 12,413,863 | 81,942 |
| MedicationClinicalBrandSpecificDrug | 113762.1.4.1010.5 | 5,206,499 | 33,248 |
| MedicationClinicalGeneralDrug | 113883.3.88.12.80.17 | 7,210,908 | 48,694 |

The files total 24,831,270 bytes. I compared the Publisher envelopes in the November IG corpus after replacing the resources with two `tx-resource` parameters and one `valueSet`, and removing the legacy cache parameter. One envelope contributes exactly 493 bytes. It includes a US SNOMED version preference, English display language, a 10,000 limit, incomplete expansion flag, count 1,000, offset zero and flat output. No padding or edits to the VSAC files are required.

The resulting **24,831,763 bytes** match the first HTTP Content-Length exactly. The later body length was 24,831,889 bytes, a difference of 126. The larger nginx request lengths include headers. The capture lacks bodies, so matching the size and names supports a reconstruction without proving identity.

```sh
python3 tools/measure/traffic_paths.py --upload "$D/medication.json"
sha256sum "$D/medication.json"
```

Expected SHA-256 for the reconstruction is `4e4fdb5f8ff88d5bea295ee7471ff7be4d810826d4728b0ff24e38626a0119f6`. The live probe constructs the bytes in memory and starts a new local cache for the POST. It never reads the private capture.


The JS handler logged the three names in the same order and sent 167,312 uncompressed bytes in every run, exactly the size in the log. Rust sent 167,323 bytes. The normalized JSON matched, including the 1,000 returned entries in order. The small response follows from the requested page size. The client creates a fresh cache session and sends all three resources in a single POST to `/r4/ValueSet/$expand`. The other traffic probes are GETs.

## Comparison with local upstream

I ran three rounds, each on a fresh server process for each implementation, alternating which went first. The first round also included unmodified Rust. The driver waited for metadata and startup indexing, then issued each request once in the order below. The machine was shared, so all figures are provisional. These ranges are the minimum and maximum of three end-to-end loopback times including reading the response, excluding client JSON processing and cache creation. They describe this workload, with warm filesystem caches and progressively warmer internal indexes. They cannot be compared directly to nginx times.

- Rust used the five refactors above (`server-quality`), with answer reuse disabled. Upstream JS used commit `459edea1`, Node 24.16.0, default application caches and a 3,600 MiB old-space limit. The deployed revision is unconfirmed. Each server was pinned to CPUs 0–2, the driver to CPU 4. Servers were run one at a time.
- R4 core 4.0.1, THO 7.5.0, LOINC 2.83 (JS 2.83f), international SNOMED 20260701, US SNOMED 20250901, RxNorm 03022026 and ICD-10-CM from `fhir.tx.support#1.0.4`. JS used its classic providers and Rust used its own edition files. VSAC GET used the three latest definitions in the local VSAC mirror. The large POST carries its own earlier definitions.
- TW and IPS use installed TW Core 1.0.0 and IPS 2.0.1 definitions with a 1,000-entry page as proxies for the missing cached POST bodies. I could not reconstruct the Australian medication request or match its edition. The unknown LOINC version returned 422 on each implementation. I could not reproduce the multi-second delay observed in production.

`JSON` means matching parsed JSON after removing expansion identifier and timestamp. For search, I compared the one resource and Bundle counts, excluding the wrapper. ICD rows count top-level concepts only. Other labels name the differing fields. For implicit value sets the creation date varies. For VSAC GET and TW, Rust alone declared the status property in a backported expansion extension. All ordered rows and reported totals matched, including the total-only requests. HTML was checked only for status and markup. The original Rust run agreed with the refactored one under the same checks, allowing generated dates.

| Probe | Rows / total | Rust ms | JS ms | Comparison |
|---|---:|---:|---:|---|
| bad-version | – | 1.67–1.70 | 6.97–8.61 | JSON |
| bad-version-html | – | 0.24–0.30 | 3.30–4.18 | status |
| icd-search | 22 / 1 | 136.35–159.77 | 409.33–434.72 | JSON |
| icd-read | 22 | 539.12–549.02 | 488.08–508.68 | JSON |
| PR | 25 | 121.22–132.05 | 1028.38–1058.94 | date |
| blood | 25 | 100.17–106.26 | 452.05–490.79 | date |
| URINE | 25 | 29.93–30.41 | 228.94–269.31 | date |
| blood volume | 40 | 38.54–39.51 | 48.33–58.80 | date |
| simple | 0 / 1041 | 0.69–0.76 | 36.47–38.05 | date |
| minus | 0 / 1019 | 292.38–302.74 | 157.03–159.92 | date |
| minus-disease | 0 / 1011 | 0.75–1.07 | 139.26–145.83 | date |
| us-minus | 0 / 991 | 293.45–294.77 | 156.96–170.34 | date |
| us-and | 0 / 0 | 0.66–0.80 | 133.02–144.63 | date |
| minus-page | 40 / 1011 | 1.81–2.19 | 11.41–14.99 | date |
| and | 0 / 22 | 0.53–0.65 | 135.28–149.97 | date |
| and-minus | 2 / 2 | 0.52–0.59 | 132.38–147.72 | date |
| six-roots | 16 / 16 | 0.97–1.13 | 136.97–144.59 | date |
| disease | 8 / 8 | 0.56–0.62 | 133.55–141.67 | date |
| blood sugar of high | 1 / 1 | 0.72–0.75 | 39.72–42.30 | date |
| set silicone bond | 0 / 0 | 0.34–0.47 | 1.84–2.00 | date |
| VSAC | 1000 | 14.90–17.62 | 688.70–740.11 | expansion.extension |
| IPS | 1000 | 5.43–6.47 | 542.81–615.51 | JSON |
| TW | 1000 | 72.69–78.06 | 1227.30–1292.66 | expansion.extension |
| upload | 1000 | 395.83–423.87 | 870.32–917.52 | JSON |

An earlier test used the package `us.nlm.vsac#0.24.0` for the GET. With those inputs JS returned 200 and both Rust builds returned 422. The child ending in `1010.5|20240627` reports a partial stored expansion (0 of 29,842 codes), which Rust explicitly refuses. This remains a compatibility issue. The mirror GET and the separate reconstructed 0.19.0 POST both succeeded.

### Interference and uploads

In a separate experiment, one client repeatedly validated LOINC 718-7, with a minimum of 10 ms between starts. A second client alternated PR and minus-page, one at a time with at least 1/28 second between starts. After warming each case, I alternated the order of three paired runs of 300 validations with and without the second client. The per-case digests agreed across both servers, excluding generated fields. Each run had a different actual request rate because the clients waited for responses.

| Server | Validation p99 alone, ms | p99 with expansions, ms | Max with expansions, ms | Validations started during expansion | Expansions completed |
|---|---:|---:|---:|---:|---:|
| Rust | 0.70–0.88 | 0.70–0.81 | 1.66–3.39 | 690/900 | 123 |
| JS | 1.22–1.78 | 124.15–148.04 | 167.88–170.90 | 847/900 | 39 |

The local JS process exhibited the interference described in the reports. The test does not establish saturation throughput or isolate a single cause. Rust reserves a worker for quick requests and limits how much of the queue costly work can occupy. With these defaults and CPU affinity there are four processing workers, at most three running costly work.

In [the POST handler](../../src/http/mod.rs), Tokio reads the entire body asynchronously before queue admission. An incomplete upload consumes a connection, buffering and byte permits as bytes arrive. The default per-body limit is 32 MiB (413), with 256 MiB shared across reading, queued and running bodies (503 with Retry-After). The latter counts received bytes, excluding allocation slack, parsed trees and other process memory. The default connection count has no explicit application cap. Slow clients can still compete for sockets and memory.

[Body deadlines](../../src/http/body.rs) enforce both a 10-second idle limit and a cumulative deadline of 10 seconds plus bytes received divided by 65,536 bytes/s (408). A steady 24,831,763-byte upload over 45 seconds would pass. The separate processing deadline starts after body receipt. The Rust tests cover 80 stalled uploads alongside a quick request, a slow steady transfer, and exhaustion of the body budget. A proxy may also buffer requests before the server sees them.

For a direct slow-client check, I spread the reconstructed payload over 181 writes spaced 250 ms apart. During the 45.00-second transfer, a second client opened a new connection every quarter-second and validated LOINC 718-7. All 180 validations matched the expected digest. The slowest took 1.15 ms. The final build returned 200 with the matching expansion 533 ms after the last write. This is a single functional check, with no proxy.

### Why Rust sometimes lost

**SNOMED**. The first broad inequality per edition built a shared [relationship index](../../src/edition/ecl/refine.rs). With 512 or more candidates, an eligible request scans active links across the edition to build a compressed sparse row index. A concurrent caller can use SQL while it builds. A separate Linux perf recording of two requests per edition showed 78% of CPU samples under SQLite stepping. RSS rose about 96 and 92 MiB across the first calls in that recording, including mapped pages. Those deltas do not measure the index size alone.

A separate unprofiled fresh process repeated the identical query twice per edition. International went from 299.45 to 0.65 ms in Rust and 216.53 to 10.42 ms in JS. US went from 297.05 to 0.97 ms in Rust and 160.51 to 9.56 ms in JS. Answer reuse was still off in Rust. In JS, `tx/sct/structures.js` reads the fields needed for refinement from an existing 40-byte relationship record. In this setup the cache file is memory mapped. Its separate `tx/sct/ecl-memo.js` stores results keyed by edition and expression. A different expression can therefore benefit from the shared Rust relationship index while missing the JS result cache. I would test a selective SQL plan for the first request against the current strategy, recording both first-use cost and the break-even number of follow-up queries. Eagerly loading all editions would spend memory on potentially unused indexes.

**ICD-10-CM**. The response was 28,675,338 bytes. The original read called `rest_page`, which projected a stored resource through `Value::clone` after restoring its concepts. The CPU profile across three reads and one search included parsing, cloning map entries, serialization, dropping JSON values and allocator work. Full JSON search already writes from compacted source text. The follow-up uses that same writer for CodeSystem JSON reads after resolving the exact ID, including a distinct read body for factories. R3 conversion, XML, other resource types and 404 handling retain their existing paths.

### Follow-up measurement of the read path

Three more fresh process pairs alternated order on the same request sequence, with Rust answer reuse off. All 24 cases matched in all pairs under the checks above. The two JSON Accept types (`application/fhir+json` and `application/json`) also produced byte-identical ICD-10-CM bodies in a separate check, SHA-256 `d3f56139e1273921c0c357ff41d4df1c7cb327eb70b736ed3f00143126717764`.

| Measurement | Before | Direct JSON |
|---|---:|---:|
| ICD read, ms | 548.23–558.39 | 84.28–88.14 |
| RSS change over the ICD read, MiB | 393.80–418.70 | 28.90–30.30 |
| Medication POST at end of sequence, ms | 413.35–428.35 | 531.28–545.21 |
| Sum of 24 request times, ms | 2115.61–2133.99 | 1777.35–1789.81 |
| Medication POST alone, ms | 579.47–589.67 | 570.83–585.12 |

The increase on the later POST depends on what preceded it. The isolated runs overlap. In a separate diagnostic pair, the ICD read incurred 107,450 minor page faults before and 7,688 after. The later POST incurred 13,897 before and 81,107 after, with zero major faults on both requests. This is consistent with the original JSON tree leaving allocated pages available for reuse. The new path avoids touching many of those pages until the upload. Across the sequence, total request time and process peak RSS both fell.

## Isolating the five initial changes

Each of three rounds rotated the starting binary. `server-base` is the baseline, `server-projection` adds batch and property changes, and `server-quality` adds HTTP parameter indexing, diagnostic stages and single-edition alignment. This experiment predates the separate read-by-ID optimization. R4, jemalloc, same CPU pinning as above, 100 ms preflight and one second per cell. Every timed answer was checked against the reference, including issue and row order. All 54,295 matched and the answer reuse metrics showed zero hits. Ranges are min–max of per-run means. On a shared machine, interpret overlapping ranges as inconclusive.

| R4, reuse off | server-base | server-projection | server-quality |
|---|---|---|---|
| batch cpu_ms | 2.528–2.633 | 2.617–2.850 | 2.564–2.608 |
| batch wall_ms | 2.657–2.757 | 2.743–2.994 | 2.683–2.734 |
| lookup cpu_ms | 0.837–0.876 | 0.695–0.893 | 0.727–0.777 |
| lookup wall_ms | 0.992–1.028 | 0.859–1.069 | 0.883–0.934 |
| validate cpu_ms | 0.207–0.212 | 0.196–0.212 | 0.198–0.214 |
| validate wall_ms | 0.330–0.341 | 0.288–0.333 | 0.298–0.333 |
| diagnostics cpu_ms | 0.271–0.323 | 0.310–0.317 | 0.315–0.340 |
| diagnostics wall_ms | 0.417–0.467 | 0.427–0.466 | 0.426–0.469 |
| properties cpu_ms | 4.871–6.901 | 6.265–6.558 | 5.262–6.484 |
| properties wall_ms | 5.348–7.168 | 6.534–6.826 | 5.546–6.794 |
| designations cpu_ms | 4.622–4.894 | 4.736–5.489 | 4.887–5.280 |
| designations wall_ms | 5.054–5.150 | 5.029–5.778 | 5.148–5.552 |

Only the lookup with an ignored inline 512-concept CodeSystem had clearly separated baseline and final ranges for both CPU and wall time. The other probes cover 100 batch entries sharing a local system, single LOINC validation, a three-coding failure, and 256-entry ICD-11 property and LOINC designation pages. The designation ranges barely overlap and merit longer runs before claiming a benefit or ruling out a regression. These are targeted tests. The large upload's advantage over JS was also present before the refactor (398 ms in the baseline sample).

## Startup and memory

The readiness probe requests metadata. Idle RSS was sampled after startup tasks settled. Peaks cover the entire process, including startup and any mapped pages. The refactor experiment used the smaller resource set in `paths.json`. The series named round and icd used `mirror.json` with the traffic resources. The second of those series pairs the five-refactor build with the additional read optimization.

| Series | Server | Metadata ready (s) | Idle RSS (MiB) | Peak RSS (MiB) |
|---|---|---:|---:|---:|
| Refactors | base | 0.51–0.57 | 301.90–315.90 | 892.50–906.30 |
| Refactors | projection | 0.55–0.56 | 297.70–321.10 | 886.50–911.90 |
| Refactors | quality | 0.50–0.56 | 297.40–321.50 | 891.90–911.40 |
| round | quality | 0.51–0.56 | 377.50–401.90 | 1362.70–1459.20 |
| round | js | 8.64–8.78 | 1204.10–1217.30 | 2978.30–2987.80 |
| icd | quality | 0.51–0.61 | 374.60–389.40 | 1420.90–1443.30 |
| icd | read | 0.50–0.52 | 383.10–395.50 | 1326.40–1342.20 |

## Correctness checks and reproduction

The five-refactor build passed formatting, Clippy and 1,504 tests including ignored tests. Across the 3,534 R4 and 206 R5 recorded requests, the change produced zero normalized response differences against `t270b`. The per-case JS comparison files matched exactly. The existing JS differences are 40 R4 metadata, three R4 expansions and three R5 metadata. The official suite at `ec07530` had unchanged outcomes per case (R4 2,194 pass, 8 fail, 25 skip and R5 2,211 pass, 8 fail, 8 skip).

A minimal R4 differential run with seed 20261213 and nine families gave identical classifications, signatures and HTTP statuses before and after. Of 395 cases, 368 were exact or canonical matches, six were accepted diagnostic trace variations, 13 had ordering differences and eight had semantic differences. No transport or 5xx errors occurred. See `fuzz-quality/report.md` under the run directory for the remaining flags and inline system cases. The historical gate comparator and these fuzz families use different corpora.

I repeated formatting, Clippy for the main crate, all 92 HTTP tests including the new byte comparison, both recorded corpora and both official suites on the read change. No case outcome or normalized replay body changed. The full workspace test and differential fuzz counts above apply to the preceding five changes. The final release binary (`server-read`) has SHA-256 `1bad4c7d1e876e9eaf09bf3567938cb8a3ed09c541eb2f080033d2ebd5d94665`.

Use fresh output directories and build the named release binaries first. The run directory retains the manifests, timing records, server hashes, logs, per-case reports and compressed reconstruction. Rebuild the package store and scratch servers as needed. Use `--only upload` to run the POST alone. For the timing table, run the full sequence on a fresh server for each sample.

```sh
export D="$(realpath ../.agent-scratch/fhirsmith-next/runs/server-quality-2e26180)"
export TMPDIR="$D/tmp"
export FHIRSMITH_PACKAGE_STORE_DIR="$D/pstore-gate"
python3 tools/measure/server_paths.py "$D/paths.json" "$D/new-run" \
  "$D/server-base" "$D/server-projection" "$D/server-quality" --seconds 1
# Start one local server on 127.0.0.1:19783 with the editions above.
# For Rust, use the mirror.json manifest with --answer-reuse off.
taskset -c 4 python3 tools/measure/traffic_paths.py --port 19783
# Restart the server before the separate interference test.
taskset -c 4 python3 tools/measure/traffic_paths.py --port 19783 --interference
```

## Recommended SNOMED experiment

The inequality here is existential. A concept can have a relationship to an included target *and* another relationship to an excluded one. Subtracting the equality set from the set of all holders would wrongly drop such concepts. International had 22 of these.

I tested an alternative outside the server (`postings.cjs` in the run directory). I read the focus and target hierarchy from kind 4 of `ix_set` and partitioned the existing kind 5 subject bitmaps for attribute 363713009 by whether their target was in the requested set. I unioned the subject IDs within each partition and intersected with the focus. The 134 international bitmap payloads total 28,199 bytes and the 136 US payloads total 28,907 bytes, excluding hierarchy and SQLite overhead. This reproduced 1,041 international matches, 1,019 after MINUS and 1,011 after excluding disease, plus 991 US matches after both exclusions. This checks totals only. It is not a timed server implementation.

I recommend extending `Plan::hits` for a single named, forward, ungrouped, concept-valued inequality with default cardinality and bounded posting cost. Compare full sets and page order to both existing evaluators, including mixed targets, no relationships, wildcard values, inactive concepts and cancellation. Retain the general path for grouped conditions, cardinalities, mixed literals and high-cardinality attributes. This tests the existing index before adding per-edition data. Separately, selective background warming could help frequent grouped refinements. A new disk representation would need version checks, regeneration on edition replacement and parity with the SQL fallback.

### What warming would cost

I ran the existing `csr_first_refinement_cost` measurement twice per file within one invocation, one edition at a time, pinned to CPU 1. Of the 22 files named by `config/replay.t1.local.json`, 21 built a relationship index. The sum of their rounded `LinkCsr::memory_bytes()` estimates was about **183 MiB**. The first build times sum to **6.62 seconds** on this machine. This is a sizing exercise with two samples, excluding database opening and other startup work. It does not measure simultaneous startup or total RSS. International 20260701 and US 20250901 were each 8.9 MiB, UK 20261021 was 45.2 MiB.

The measurement assumes an index can always be built and failed that assertion on AU 20230731. Active refinable links include a group ID of 2,147,423,932, outside the index's `u16` range. Normal requests can fall back to SQL when the builder returns None. Any warm-up should treat this as an unavailable optimization. The release gate uses the international fixture for this test and passed.

**Decision proposed**. First use the existing postings for the common inequality. For other broad refinements, consider optional background warming after readiness for the few editions with sustained demand. Build one at a time, respect a memory budget, and leave the rest lazy. A persisted, versioned index is worth considering if first-use stalls still matter across many editions. No startup or edition format changes were made.
