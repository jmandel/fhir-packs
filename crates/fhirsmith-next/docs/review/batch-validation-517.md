# Batch and multi-coding validation

Follow-up to [successful validation](validation-projection-517.md). The baseline release binary has the same SHA-256 as that experiment's candidate. The [local run](../../../.agent-scratch/fhirsmith-next/runs/batch-validation-517/) contains the measurements, direct comparisons, and gate reports.

## Reuse boundaries

The batch handler already prefetches raw rows. For a ValueSet batch it can also bind the inherited view once and reuse the first successfully compiled compose, including imports, filter plans and required supplement checks. Only entries supplying coding inputs alone qualify. Any other local parameter, including a local value set, resource, language, supplement or version rule, gets independent binding. Each entry still runs parameter policy, input checks, coding validation and diagnostic rendering. A failed compilation cannot populate the cache.

Within one CodeableConcept, successful checks can be reused for an identical coding. For two codings the server compares them directly. For longer lists it records one recent index per code from the first 256 positions and checks full JSON equality before reuse. A code present in several systems or with multiple displays can miss reuse safely. Diagnostics and ConceptMap checks still see every position. Neither optimization adds startup work or retains entries across requests.

## Measurement

Run `python3 tools/measure/validation_probes.py PORT_A PORT_B --pids PID_A PID_B --batch --blocks 24 --repeats 65` with the R5 servers on CPU 4 and the client on CPU 2, then swap the servers and repeat. Both servers have sct-test-20250909 installed. The client checks all result flags and requires byte-identical responses throughout warmup and measurement. The table reports median microseconds per operation and median paired changes across 48 alternating pairs of blocks, with server CPU from Linux scheduler counters. These serial loopback measurements do not estimate concurrent throughput.

Each batch alternates 32 SNOMED codings inside and outside the disease hierarchy. The mixed case overrides eight entries to accept the whole edition. The all-local case supplies the filter separately in every entry. The CodeableConcept cases use a supplied 32-code system, varying the number of codings and unique codes.

The first implementation hashed the entire coding. It cut server CPU by 37.2% for repeated codings but added 3.4% for 32 distinct codings, with higher CPU in 47 of 48 pairs. That led to the cheaper lookup above. The first implementation's measurements are in `trial/long.md`.

| Case | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| batch-inherited | 1582.1 | 1063.2 | -32.9% | 48 | 1365.9 | 870.5 | -36.4% | 48 |
| batch-mixed | 1457.9 | 1065.7 | -26.1% | 48 | 1239.1 | 877.2 | -29.6% | 48 |
| batch-all-local | 1699.4 | 1719.8 | +2.8% | 17 | 1450.7 | 1476.8 | +2.6% | 17 |
| concept-2-2-unique | 262.9 | 274.3 | +0.9% | 22 | 145.1 | 144.1 | -1.2% | 26 |
| concept-32-32-unique | 624.1 | 633.6 | +2.9% | 20 | 460.4 | 470.2 | +1.7% | 17 |
| concept-32-4-unique | 633.2 | 443.1 | -31.3% | 47 | 455.1 | 281.7 | -37.7% | 48 |

The table uses the repeat after the test processes finished. The earlier run alongside tests (`long.md`) showed the same direction on inherited batches (−30.7%), mixed batches (−27.0%), repeated codings (−31.6%) and all-local batches (+3.2%). The last case pays overhead without sharing a target. For 32 distinct codings the earlier latency change was −0.8% and CPU change +0.8%. Treat the distinct case as a small potential cost, with no demonstrated gain.

## Correctness

* The six measurement cases matched JS `aad63954` for R4 and R5, comparing status and complete parsed JSON. An extra six cases per release covered an identical pair, display diagnostics, a different version, a different system, 260 codings and missing code. All matched previous Rust. Only the version case differed from JS, as described below.
* Replaying 3,534 R4 and 206 R5 calls produced zero normalized differences against prior Rust. Within Rust, 479 expand/validate round trips and 10 batch/single equivalence checks passed. These checks use the same Rust endpoint for both harness URLs.
* The official suite at `7c7c7fd9` had the same ordered results across 2,247 report entries per release, including duplicate names. R4 had 2,214 passes and 25 skips. R5 had 2,231 passes and eight skips. The same eight failed in each release, six offline Estonian ecosystem cases, CPT paging and SNOMED version inventory.
* Rust library, core, ecosystem and regression tests passed with 954 successes and 109 ignored. Clippy passed with warnings denied for the library, core and ecosystem targets.

## Separate version-resolution discrepancy

POST [this two-code request](versionless-coding-517.json) to `/r5/ValueSet/$validate-code`. It supplies a complete CodeSystem without a version and includes it without a version. One coding is valid. A different code in that system names version `unknown`.

* JS at `aad63954` returns false with `VALUESET_VALUE_MISMATCH_DEFAULT` (rendering the default as `null`) and `UNKNOWN_CODESYSTEM_VERSION`.
* Baseline Rust returns true with `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED`. Rust drops the empty compose version in `resolve_coding_version`, falls back to the unavailable supplied version and downgrades the unresolved system when another coding matches.
* The R5 matrix varied coding order, repeated versus distinct codes, and the presence of a valid companion. All eight controls with CodeSystem.version set to `1` agreed, with and without an include version. Without CodeSystem.version, all three two-coding variants differed on result. The single-coding variant returned false on both with different diagnostics.

This merits a separate decision on how an available but unversioned provider should be represented during version selection. Treating a missing version as literal text `null` would risk conflating it with a real version string.
