# SNOMED first-use cost in the Rust server

This follows the [December traffic probes](server-quality.md). It compares the Rust server with the direct CodeSystem JSON read (`server-read`, SHA-256 `1bad4c7d1e876e9eaf09bf3567938cb8a3ed09c541eb2f080033d2ebd5d94665`) to a change in [ECL refinement evaluation](../../src/edition/ecl/refine.rs). Scope is a single Rust server. No changes to startup, the shared file format, or the importer.

## What the server can answer from the file

Consider `<404684003:363713009!=(<<17621005 OR <<281301001)`. A concept qualifies when **at least one** active link of that attribute has a target outside the specified set. A concept with both kinds of link qualifies. Subtracting all holders of the permitted values from all holders of the attribute would incorrectly lose 22 international concepts in this example.

The existing `ix_set` table already groups subjects by attribute and target. For one named, forward, ungrouped link attribute with the default cardinality, the new path combines the subject lists belonging to targets outside the specified set. The caller intersects that set with the focus. An ordinary equality already has a direct route. Grouped conditions, explicit counting, mixed shapes and reverse links retain their existing evaluation.

The optimization applies when the candidate count reaches the existing 512-candidate build threshold or the focus is unrestricted. It stops at 256 distinct targets or 65,536 decoded memberships. These conservative cost limits bound work even when the target set is large. Crossing a limit discards the partial answer and falls back. Once an edition's full relationship index exists, the existing in-memory evaluator takes priority.

## Ownership and memory

[Catalog loading](../../src/catalog/load.rs) creates one shared object per edition source. The release catalogs bind different resources but clone the same source references. Each [pooled reader](../../src/catalog/readers.rs) has its own SQLite connection and shares the edition's [index cell](../../src/edition/caches.rs). A single builder populates the cell. Concurrent readers can use the SQL fallback during construction. The resulting relationship graph is paid for once per source in that loaded catalog generation, regardless of the worker count. Connections, per-request allocations and temporary query sets are additional. During reload, old and new generations can coexist until old requests finish.

The previous measurement of the index's data structures was 8.9 MiB each for international 20260701 and US 20250901. A process's resident memory also counts file pages touched through SQLite mappings. Measuring both avoids attributing the entire change in resident memory to the retained index.

## Experiment

The run directory is `../.agent-scratch/fhirsmith-next/runs/ecl-postings-2e26180/`. In each of three rounds the two release binaries ran separately on CPUs 0–2 with the driver on CPU 4. The starting binary alternated. Each process served metadata and settled before the first query. This measures first use in a fresh process with warm filesystem caches. Rust answer reuse was off. Host load was shared, so results are provisional.

[The driver](../../tools/measure/ecl_paths.py) issues the twelve SNOMED traffic probes in order, followed by 100 repeats per edition, a grouped refinement, its repeat, cardinality and high-value-count probes, then 100 further international repeats. Each response must match the first baseline sample, including the ordered contents, total, parameters and other fields except the generated implicit ValueSet date and expansion identifier/time. A grouped refinement after a series of inequalities tests whether a later request still has to build the general index.

The first experiment combined bitmaps by repeated set unions (`paired/`). This saved first-use work but repeatedly copied a growing result for sparse subject lists. The second experiment (`final/`) collects the bounded list of IDs once and uses the set constructor to sort and deduplicate them.

## Results with the final collector

Binary SHA-256 `3a469847e9b633293c6dc18bd54c78a067cc9d989a2fb8dc74bea945003dfb22`. Times are min–max over three runs. Repeat cells show the range of the three per-run means. The elapsed time includes the HTTP response, excluding comparison. CPU time covers the server process. The initial ten probes through `disease` took a combined 637–647 ms before and 22–23 ms after. RSS at that point was 567–593 MiB before and 404–419 MiB after. Each build answered 948 requests. No normalized response differed.

| Case | Rows / total | Before ms | After ms | Before CPU ms | After CPU ms |
|---|---:|---:|---:|---:|---:|
| simple | 0 / 1041 | 2.473–2.808 | 2.436–2.502 | 0.966–1.198 | 1.061–1.163 |
| minus | 0 / 1019 | 322.326–334.800 | 1.521–1.636 | 318.066–332.998 | 1.383–1.496 |
| minus-disease | 0 / 1011 | 0.639–1.009 | 1.517–1.594 | 0.516–0.837 | 1.394–1.451 |
| us-minus | 0 / 991 | 300.874–303.791 | 1.672–1.886 | 299.660–302.247 | 1.546–1.751 |
| us-and | 0 / 0 | 0.591–1.103 | 0.634–0.691 | 0.460–0.688 | 0.530–0.594 |
| minus-page | 40 / 1011 | 2.977–3.411 | 7.433–8.303 | 2.582–2.932 | 7.063–7.917 |
| and | 0 / 22 | 0.577–0.882 | 1.436–1.502 | 0.342–0.749 | 1.292–1.358 |
| and-minus | 2 / 2 | 0.476–0.589 | 1.469–1.579 | 0.364–0.463 | 1.354–1.468 |
| six-roots | 16 / 16 | 0.973–1.378 | 2.234–2.556 | 0.812–1.256 | 2.107–2.425 |
| disease | 8 / 8 | 0.520–0.886 | 1.023–1.181 | 0.410–0.679 | 0.915–1.031 |
| blood sugar of high | 1 / 1 | 0.784–0.844 | 1.003–1.061 | 0.591–0.696 | 0.888–0.947 |
| set silicone bond | 0 / 0 | 0.451–0.618 | 0.492–0.666 | 0.261–0.456 | 0.395–0.550 |
| minus-repeat | 0 / 1019 | 0.482–0.534 | 1.252–1.347 | 0.334–0.391 | 1.110–1.197 |
| us-minus-repeat | 0 / 991 | 0.547–0.632 | 0.968–0.984 | 0.397–0.486 | 0.779–0.841 |
| group | 40 | 3.665–5.145 | 303.468–313.746 | 3.256–4.901 | 301.995–312.063 |
| group-repeat | 40 | 3.502–4.687 | 3.218–3.751 | 3.303–4.383 | 3.073–3.496 |
| multiple | 40 | 2.642–3.546 | 2.370–2.632 | 2.349–3.309 | 2.173–2.494 |
| many-values | 40 | 4.344–4.866 | 3.346–6.040 | 4.201–4.607 | 3.142–5.807 |
| minus-after-group | 0 / 1019 | 0.487–0.615 | 0.507–0.573 | 0.363–0.475 | 0.377–0.429 |

The first use saves about 300 ms per edition. The cost shifts to the first later query that genuinely needs the general evaluator, as the grouped probe shows. With only the international edition later needing that index, summing all single-shot cells still favored the new path (339–348 ms against 653–664 ms). The two collectors had overlapping international repeat ranges, and the second was slightly faster on US repeats. Neither matches the cost of a prebuilt relationship index on a busy edition. On this machine, several hundred repeats of the same international expression would pay for one build. That is a workload-specific estimate, not an automatic promotion threshold.

The paged MINUS query also became more expensive before the full index existed. The new path is primarily a first-use and memory improvement. After the grouped query, the international repeat ranges overlap again.

## Parity evidence

- The twelve recorded-query probes matched local JS at `459edea1` for all three rounds, checking request digests, status, full ordered rows and field digests after the same exclusions. These are searches reconstructed from the reports and tested against the same local data, not production response captures.
- The additional test matrix checked 24 attributes each in international and US editions. It used single and paired excluded targets, descendant sets, broad and restricted focus, and nonzero offsets. All 144 requests matched the prior Rust binary on status, totals and normalized response digests.
- Across 3,534 R4 and 206 R5 recorded requests, no normalized Rust response changed. The per-case JS comparison files stayed identical, including the existing 43 R4 and three R5 differences. Official suite outcomes were unchanged (R4 2,194 pass, 8 fail, 25 skip and R5 2,211 pass, 8 fail, 8 skip).
- Direct evaluator tests compare the new inequality path to reading each candidate's relations and to the full in-memory graph on the pinned international fixture. Synthetic cases exercise mixed targets, duplicate links, inactive links, missing attributes, cancellation and fallback after exceeding the target budget.
- Formatting, Clippy with warnings denied for the main crate's library and tests, and all 567 release library tests including ignored tests passed.

## Selective warming experiment

In three fresh server processes I issued a grouped expansion against international SNOMED through R4, repeated it, and requested it through R5 with an explicit international edition. I also tried the unqualified R5 URL, then sent three R4 requests simultaneously on separate connections. All calls ran on a single server per round. The table gives ranges of client timings and changes in resident memory over each step, including the entire concurrent group in the memory columns. The time range for that group covers all nine requests. These are Linux process measurements and include temporary buffers and allocator retention.

| Probe | Latency ms | RSS change MiB | Anonymous MiB | File MiB |
|---|---:|---:|---:|---:|
| prewarm | 340.44–369.73 | 101.07–103.16 | 14.37–16.53 | 86.63–86.73 |
| R4 | 3.38–4.71 | 0.00–0.02 | 0.01–0.02 | 0.00–0.00 |
| R5-intl | 3.56–4.82 | 0.00–0.02 | 0.00–0.01 | 0.00–0.00 |
| R5-default | 334.98–375.82 | 95.69–97.95 | 9.46–11.71 | 86.23–86.24 |
| three | 3.60–13.57 | 9.60–10.23 | 3.63–4.23 | 5.97–6.00 |
| intl-minus | 0.97–1.46 | 0.63–0.66 | 0.01–0.03 | 0.62–0.63 |
| us-minus | 0.99–1.53 | 0.63–0.64 | 0.00–0.01 | 0.62–0.63 |

The unqualified R5 query selected **US 20250901** in this test configuration. Its `used-codesystem` parameter and the additional US file pages in `/proc/PID/smaps` confirmed that this was a separate edition. The explicit R5 international request reused R4's index. Three concurrent workers added some connection and scratch memory, with no additional index builds. The measurements support the shared ownership established by the reader test.

**Recommendation**. Leave startup lazy by default. For a deployment known to need grouped queries immediately, an optional post-readiness warm-up of a specific edition is viable. It shifts the first grouped request's cost, including touching roughly 86 MiB of file pages, to a predictable point. The probes used normal HTTP requests. No automatic warming is enabled.

If broader first-use latency warrants more work, measure a first SQL evaluation with a single background build on repeated demand. The builder already lets concurrent callers use SQL. Earlier [measurements](server-quality.md) point to SQLite row iteration as the main build cost. Splitting link and literal loading is also worth testing for grouped concept-only conditions. A new persisted graph would duplicate relationship data and require a shared format decision. The current change needs neither that duplication nor a new import.

## Reproduction

Start each release server separately with the run directory's `mirror.json`, CPU affinity 0–2 and `--answer-reuse off`. Wait for metadata readiness and startup indexing. Use the actual server PID for the CPU and memory samples. Restart between samples and alternate order. Logs, resource counters, per-request data and the launch scripts are under the run directory.

```sh
taskset -c 4 python3 tools/measure/ecl_paths.py --pid "$BASE_PID" > baseline.jsonl
# After restarting on the changed build
taskset -c 4 python3 tools/measure/ecl_paths.py --pid "$NEW_PID" --reference baseline.jsonl > candidate.jsonl
```
