# Version selection across distinct codings

This follows [local batch reuse](versionless-batch-517.md). The [local run](../../../.agent-scratch/fhirsmith-next/runs/coding-resolution-517/) contains the server profiles, timings, replay captures and official reports. The comparison starts at `dca5a53`.

## What changed

Validation used to walk the compiled ValueSet for each coding, clone system and version strings, rebuild a set of distinct versions, then traverse the imports again to collect all matching includes.

* The compiled target now stores an ordered list of distinct included editions on first use. It is shared across codings and batch entries using that target. The list lasts for the request. It holds one pair per distinct system and version. There is no startup work or per-worker edition index.
* Version selection reads that list, sorting only when an unversioned coding has multiple possible releases. The matching include search stops on the first applicable clause and preserves the first system match as fallback. A visited set prevents repeat visits through shared imports.
* Stored expansion rows only copy a system and version when adding a new pair. Supplement checks that need an edition walk skip it when no supplement was requested. Exclusions remain part of the supplement checks and stay out of coding version selection.

## How to repeat

Use two release servers with the same R5 manifest and sct-test-20250909. Pin both to CPU 4 and the client to CPU 2. Run `python3 tools/measure/validation_probes.py PORT_A PORT_B --pids PID_A PID_B --resolution --blocks 24 --repeats 65`. Reverse the server positions and repeat. For the existing controls use `--batch --blocks 16 --repeats 30` in both directions. The client checks the result flags and requires byte-identical responses. Each comparison alternates server order across paired blocks.

The resolution cases share a supplied system with 32 concepts. The flat controls submit one coding or all 32. The imports case adds eight nested ValueSets. The versions case supplies two editions. The stored cases supply a 256-row expansion and submit only known codes. The tables give median microseconds per operation across block averages. Changes are median paired percentages. CPU comes from Linux server thread scheduler counters. These serial loopback timings measure neither concurrent throughput nor tail latency.

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| flat-one | 242.7 | 236.7 | -2.6% | 28 | 131.6 | 126.6 | -2.2% | 34 |
| flat-32 | 679.3 | 666.0 | -4.1% | 28 | 494.5 | 473.7 | -2.2% | 37 |
| imports-32 | 1044.1 | 1025.5 | -3.8% | 27 | 836.2 | 818.9 | -3.1% | 36 |
| versions-32 | 1124.6 | 1115.5 | -1.4% | 26 | 877.7 | 848.1 | -2.6% | 35 |
| stored-one | 592.3 | 553.8 | -3.9% | 32 | 388.3 | 368.6 | -4.6% | 39 |
| stored-32 | 1235.5 | 951.8 | -20.5% | 47 | 950.7 | 720.6 | -23.0% | 48 |

| Case | HTTP before | HTTP after | HTTP change | Faster / 32 | CPU before | CPU after | CPU change | Lower / 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| batch-inherited | 1105.6 | 1101.3 | -3.2% | 20 | 892.2 | 896.3 | -0.9% | 18 |
| batch-mixed | 1076.7 | 1067.4 | -2.6% | 19 | 850.2 | 848.6 | -1.2% | 20 |
| batch-all-local | 1277.3 | 1240.9 | -0.8% | 17 | 988.0 | 995.2 | -1.0% | 17 |
| batch-distinct-local | 1860.5 | 1826.0 | -2.2% | 20 | 1587.7 | 1534.3 | -3.7% | 25 |
| batch-same-url | 1360.8 | 1310.7 | -5.4% | 23 | 1101.9 | 1067.6 | -3.6% | 24 |
| concept-2-2-unique | 296.1 | 254.5 | -13.1% | 21 | 153.4 | 148.1 | -1.8% | 20 |
| concept-32-32-unique | 659.6 | 629.1 | -3.3% | 20 | 491.6 | 465.2 | -5.3% | 24 |
| concept-32-4-unique | 430.2 | 430.7 | +3.2% | 10 | 280.2 | 281.8 | -0.3% | 17 |

The strongest result was the stored expansion with 32 codings, with lower CPU in all 48 pairs and lower latency in 47. Flat and imported workloads had modest CPU improvements. The flat 32-coding request also appears as `concept-32-32-unique` in the shorter control run. It improved in both runs. For 32 codings repeating four unique values, paired latency rose 3.2% while CPU was essentially flat. Treat small latency changes cautiously given the variation between blocks.

## CPU samples

For each 32-coding flat, imported and stored workload, `perf record -e cpu-clock:u -F 997 --call-graph dwarf,4096 -p PID` sampled the Rust server during 3,000 requests after warmup. These runs were separate from the paired timings. Percentages here are self samples within each profile, not changes in absolute CPU time.

On the stored case, `Node::walk_editions` accounted for 3.74% of baseline samples and fell below the report's 0.1% threshold. String cloning fell from 3.78% to 0.28% and `_rjem_malloc` from 8.32% to 3.92%. For flat inputs the walk itself was only 0.14% before the change. A SipHash write function still led the flat profile at 10.75%. The sample does not attribute all hashing to a particular map. A useful next measurement would separate repeated catalog key lookups from JSON field lookups.

## Correctness

* The baseline SHA-256 matched the previous run's candidate. Both release servers were built with the same Cargo settings.
* `python3 tools/measure/validation_parity.py JS_PORT RUST_PORT --release r5` and its R4 counterpart each matched JS `aad63954` on 42/42 HTTP statuses and complete parsed responses. These include the six new resolution workloads.
* No normalized response changed relative to the baseline in 3,534 R4 and 206 R5 replays. The Rust consistency checks passed 479 expansion/validation round trips and 10 batch/single checks. Both harness URLs used the Rust instance for those checks.
* The official suite at `7c7c7fd9` had identical ordered outcomes over 2,247 report entries per release. R4 passed 2,214 with 25 skipped and R5 passed 2,231 with eight skipped. Eight failed per release as before, six offline Estonian ecosystem cases, CPT paging and SNOMED version inventory.
* Rust library, core, ecosystem and regression tests passed 958 with 109 ignored. Clippy passed with warnings denied on the library, core and ecosystem targets.
