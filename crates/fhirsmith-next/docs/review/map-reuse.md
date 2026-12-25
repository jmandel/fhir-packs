# Reusing edition maps and selected CodeSystems in validation

The [hashing profile](hashing-e78f9f5.md) identified two places where validation repeatedly searches the catalog. The [run directory](../../../.agent-scratch/fhirsmith-next/runs/map-reuse/) contains the raw measurements and gate results. The baseline at eec64de produced the same binary as e78f9f5.

## Changes

1. While checking a CodeableConcept, each destination group (system and optional version) retains the edition maps for the last source system and version. For 32 codings in one group, discovery runs once instead of 32 times. Changing the source or its version replaces the entry. Empty results count. Explicit ConceptMaps, each code's translation and the order of findings still follow the original loops. The final build bypasses reuse when OCL or ecosystem discovery can run, since a failed remote lookup can appear to be an empty result.
2. Version selection passes the selected base resource directly to modifier checking. The check still covers the effective version's supplements. Specialized editions have no base to check. A procedural system supplies its own version and can still have a base resource with implicit rules or modifiers.

These changes require no startup work. The first uses one slot per destination group, released at the end of that diagnostic check. The second passes an existing resource handle within one call.

## Measurements

Use the [previous procedure](coding-resolution-517.md#how-to-repeat) with the same sct-test manifest, CPUs and alternating order. The runner checks each response against the other server byte for byte. Resolution comparisons use 48 paired blocks per case, batch controls use 32. All percentages are medians of paired changes. CPU and HTTP times are medians of block means in microseconds per request. These are serial loopback measurements with local resolution. They do not measure concurrent throughput, tail latency or the remote path.

### Baseline to final release

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| flat-one | 205.8 | 204.9 | +0.2% | 23 | 116.4 | 116.4 | +0.2% | 24 |
| flat-32 | 596.9 | 513.0 | -13.8% | 47 | 434.8 | 345.7 | -20.3% | 48 |
| imports-32 | 894.6 | 800.0 | -10.7% | 47 | 710.4 | 619.5 | -12.4% | 48 |
| versions-32 | 947.8 | 787.5 | -16.7% | 48 | 763.3 | 611.0 | -19.8% | 48 |
| stored-one | 499.8 | 511.2 | +1.3% | 13 | 338.3 | 340.3 | +0.8% | 14 |
| stored-32 | 835.4 | 750.9 | -9.6% | 46 | 656.7 | 573.7 | -12.7% | 47 |

| Case | HTTP before | HTTP after | HTTP change | Faster / 32 | CPU before | CPU after | CPU change | Lower / 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| batch-inherited | 969.0 | 979.5 | +1.5% | 15 | 814.4 | 806.1 | -0.6% | 21 |
| batch-mixed | 965.8 | 938.6 | -1.5% | 25 | 778.9 | 768.9 | -1.6% | 26 |
| batch-all-local | 1239.7 | 1234.6 | -1.3% | 20 | 1079.6 | 1078.1 | -2.0% | 27 |
| batch-distinct-local | 1645.2 | 1633.2 | -0.9% | 28 | 1461.5 | 1440.6 | -1.5% | 26 |
| batch-same-url | 1166.8 | 1165.4 | -0.3% | 17 | 1011.7 | 1008.2 | -0.5% | 18 |
| concept-2-2-unique | 238.6 | 233.5 | -0.7% | 18 | 136.0 | 132.7 | -2.5% | 28 |
| concept-32-32-unique | 550.2 | 461.4 | -15.7% | 32 | 434.5 | 345.8 | -20.5% | 32 |
| concept-32-4-unique | 381.2 | 319.2 | -16.8% | 31 | 271.7 | 207.7 | -24.2% | 32 |

### Separate effects

The intermediate build reused edition maps alone. The final build also reuses the selected CodeSystem and adds the remote guard, which allows reuse on this local manifest. Each column comes from a separate paired comparison. The percentages do not add directly.

| Case | CPU baseline to maps | CPU maps to final | CPU baseline to final |
| --- | ---: | ---: | ---: |
| flat-one | +3.6% | -6.5% | +0.2% |
| flat-32 | -12.0% | -11.3% | -20.3% |
| imports-32 | -7.2% | -6.7% | -12.4% |
| versions-32 | -8.7% | -13.5% | -19.8% |
| stored-one | +3.2% | -2.1% | +0.8% |
| stored-32 | -6.5% | -7.6% | -12.7% |

Both changes reduced CPU in separate comparisons on all four 32-coding resolution probes. In the combined build, flat-32 used less CPU in all 48 blocks and had lower HTTP latency in 47. The repeated-code case had the largest CPU reduction at 24.2%. The single-code controls bypass map discovery. Their CPU measurements rose about 3% with the intermediate build and were within 1% of baseline with both changes. The stored single-code HTTP time still rose 1.3% in the paired comparison. The batch controls showed only small changes.

## Correctness

* Live comparisons with JS aad63954 matched all 42 HTTP statuses and parsed responses in each of R4 and R5 using `tools/measure/validation_parity.py`.
* Replay against the previous Rust capture showed no normalized differences across 3,534 R4 and 206 R5 calls.
* The Rust consistency checks passed 479 expansion/validation round trips and 10 batch/single comparisons. Both harness URLs used Rust for these checks.
* The official suite at 7c7c7fd9 preserved all 2,247 ordered outcomes per release. R4 had 2,214 passes and 25 skips. R5 had 2,231 passes and eight skips. Both retained eight failures, covering six offline Estonian ecosystem cases, CPT paging and SNOMED version inventory.
* The synthetic OMOP test exercises a missing release, a code without a mapping and a code mapping to a different SNOMED concept. All 11 OMOP/UNII tests passed.
* Library, core, ecosystem and regression tests passed 959 with 109 ignored, including a new UCUM base-resource refusal test. For Rust tests only, the server package used optimization level zero and debug assertions with release dependencies. The performance probes and HTTP gates used the normal optimized release.
* Formatting and Clippy with warnings denied passed for the checked targets. After testing, the default release server matched the measured final binary by SHA-256.
