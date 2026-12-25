# Versionless CodeSystems and local batch targets

This follows the [batch validation measurements](batch-validation-517.md). The [local run](../../../.agent-scratch/fhirsmith-next/runs/versionless-batch-517/) contains parsed responses from JS at `aad63954` and both Rust builds, benchmark samples and suite reports.

## Version selection

The [two-code reproduction](versionless-coding-517.json) supplies a complete CodeSystem without a version. Its first coding matches, and the second names an unavailable version of the same system. Dropping the empty compose version too early made Rust look up only the unavailable version. It then downgraded that failure because another coding matched.

A resolved include now retains its unversioned default through version selection. The lookup can establish membership and report the mismatch and unavailable version. An unresolved include or a stored expansion alone cannot establish that default. The text `null` in the default mismatch message follows the JS rendering of a missing version. It is never used as a synthesized lookup key.

## Batch binding

The batch holds an inherited target and one local target. The latter borrows the original target parameter for equality checks, including the inline definition. A changed parameter replaces the local binding. A separate language, version rule, supplement, transaction resource, duplicate target or other setting forces independent validation. Errors during compilation do not populate the compiled target. All entries still pass the request checks, including the parameter policy.

The local benchmark repeats a 32-entry SNOMED batch with the same filter on each entry. Two controls change each target's resource ID or reuse a canonical and version with changing definitions. In the latter case groups of two entries alternate between a disease filter and the whole system. The expected result flags exercise both definitions.

## Direct comparison

Run `python3 tools/measure/validation_parity.py JS_PORT RUST_PORT --release r5` and repeat for R4 with both servers configured for the tested release. The script compares HTTP status and parsed JSON with array order intact. The request bodies match those saved by the local harness. Baseline SHA-256 matches the prior batch optimization's candidate.

| Release | Prior Rust matching JS | Updated Rust matching JS |
| --- | ---: | ---: |
| R4 | 24/36 | 36/36 |
| R5 | 24/36 | 36/36 |

These probes deliberately concentrate on the discovered failure. The counts do not estimate traffic-wide parity. The matrix covers versions on the resource and include, different coding orders, scalar and Coding inputs, repeated diagnostics, a provider with the literal version `null`, missing systems, unknown codes, and known codes outside the value set.

A matching code with the wrong version still gets an error. For a coding outside the value set, JS checks the submitted version a second time and can downgrade its unavailable-version errors when another coding matched. Rust now decides validity after this downgrade. A genuinely absent unversioned include still reports an issue at each affected coding path. Scalar `systemVersion` does not supply a version to every coding of a CodeableConcept.

## Measurement

The R5 comparison uses the same release build settings as the previous run. Both servers are pinned to CPU 4, with the serial HTTP client on CPU 2. Run `python3 tools/measure/validation_probes.py PORT_A PORT_B --pids PID_A PID_B --batch --blocks 24 --repeats 65`, then repeat with server positions reversed. Every timed response must match the baseline bytes. The table gives microseconds per operation (median block averages), median paired changes, and counts of improved pairs. CPU is from Linux scheduler counters. This measures serial loopback behavior.

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| batch-inherited | 1084.5 | 1071.8 | -1.6% | 29 | 886.8 | 874.0 | -1.5% | 35 |
| batch-mixed | 1117.7 | 1040.2 | -6.0% | 40 | 877.7 | 823.3 | -6.2% | 43 |
| batch-all-local | 1812.5 | 1195.9 | -34.0% | 48 | 1538.3 | 955.5 | -37.6% | 48 |
| batch-distinct-local | 1793.9 | 1847.9 | +3.0% | 18 | 1546.0 | 1592.7 | +2.1% | 16 |
| batch-same-url | 1528.0 | 1327.7 | -14.5% | 45 | 1293.8 | 1109.5 | -15.1% | 47 |
| concept-2-2-unique | 303.1 | 301.5 | +1.2% | 22 | 150.0 | 153.2 | +1.6% | 18 |
| concept-32-32-unique | 639.0 | 665.6 | +4.6% | 19 | 455.0 | 464.3 | +2.2% | 16 |
| concept-32-4-unique | 453.0 | 463.2 | +1.2% | 21 | 277.6 | 280.5 | +0.5% | 22 |

The common all-local workload improved in every pair, with median HTTP time dropping from 1.81 to 1.20 ms. The mixed case also benefits from repeated overrides. When every local target differs, the comparison and replacement work has no reuse to pay for it. That control cost 3.0% in latency and 2.1% in CPU. The largest coding-only slowdown was 4.6% latency for 32 distinct codings (2.2% CPU). The benchmark compares the combined patch against the previous batch build, so it cannot assign that cost to a particular code change.

## Regression checks

* The standalone direct comparison passed 36/36 for both R4 and R5 against the two live servers.
* The Rust library, core, ecosystem and regression suites passed 957 tests with 109 ignored. Clippy passed with warnings denied for the library, core and ecosystem targets.
* The prior Rust replay had 3,534 R4 and 206 R5 calls. There were no normalized differences. Within Rust, 479 expansion and validation round trips and 10 batch versus single equivalence checks passed. Both harness URLs pointed to the same Rust instance for these internal checks.
* The official suite at `7c7c7fd9` returned identical ordered results for 2,247 report entries in each release. R4 had 2,214 passes and 25 skips. R5 had 2,231 passes and eight skips. The same eight failed in each, six offline Estonian ecosystem cases, CPT paging and SNOMED version inventory.
