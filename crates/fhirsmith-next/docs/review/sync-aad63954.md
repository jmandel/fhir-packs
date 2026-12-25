# SQLite and terminology parity review, 13 December 2026

The reference is jmandel/FHIRsmith `sqlite-v2-format-round2` at `aad63954c79a2b2752bcd7fd1bd44209c12cd2bb`, with upstream `68459318` merged. The official suite is HL7/fhir-tx-ecosystem-ig main at `7c7c7fd981794d71ad58f2efa1189787217c1e39` (58 suites, 2,258 published cases). The [local run](../../../.agent-scratch/fhirsmith-next/runs/sync-aad63954/) contains the gate captures and reports.

## Files

The two local installation directories contained 41 distinct nonempty databases, including seven in `editions-r4dev-t269` and 34 in `editions-r4dev-final`. Each was staged separately, verified with `tx-import verify`, checked against JavaScript by `tools/js_edition_compat.py` and renamed into place. All 41 passed the compatibility harness. Its checks include clean refusal by stock JS for systems without a native JS provider. The harness used the Rust build with the file format changes only. The answer comparisons below use the updated server.

All 96 nonempty paths including fixture links resolve to the upgraded files. The two zero-byte `sct-20260701.db` placeholders were left untouched. Per-file SHA-256 values before and after are in `upgrade/*/*/sha.json`. Any separately pinned manifest needs the new hashes. The gate resolves paths by file name and recalculates hashes.

The builder writes `DEST.build`, writes `complete` after `integrity` and publishes after vacuum and verification. It has no separate JS-style staging database. See [the format contract](../../FORMAT-COMPAT.md) for recovery and upgrade requirements.

## Targeted comparisons

* A language reference set used in `concept in` gives 422 with `SNOMED_REFSET_NOT_CONCEPTS` in both operations. The ECL caret expression still gives 400.
* The SNOMED test edition matches 329238006 for both `1142135004 = 4000` and `1142135004 = #4000`. The numeric posting is addressed by a numeric SQLite key. This uses the existing index and adds no startup or per-worker index.
* Unknown identifiers now include `is-not-a`, module values and attribute ids. In expansion the bad include contributes no codes and gives a warning, or a 422 error in strict mode. In validation the definition issue accompanies a false result in both modes.
* The requested malformed-SCTID rule is stricter than the pinned JS worker. On the R5 endpoint with sct-test, `concept is-a bad` returned 200 in JS for both operations. Expansion warned about an unknown code and validation returned false. JS validation of `moduleId = abc` and `363698007 = abc` returned 422 with `FILTER_NOT_UNDERSTOOD`. Rust uses the requested 422 with `VALUESET_BAD_FILTER_VALUE_CODE` in all four cases. JS expansion of the last two filters agrees with Rust.
* Rust evaluates ECL directly and caches successful selections. The test with 20 distinct refinements returned 758 codes on both servers. Cancellation, timeout and recoverable SQLite memory failures during ECL evaluation map to 422 with `REQUEST_TOO_COSTLY_TIME`. The test simulates cancellation and SQLite allocation failure, then retries the same filter. It does not exhaust the host or change outer HTTP timeouts.
* A child's compose `useSupplement` stays with its checker and descendants. A request supplement reaches all branches. Conflicting expansion property URIs give 422 with `VS_EXP_PROPERTY_URI_MISMATCH`. Only a matching include supplies a display or translation. The new JS oracle also reads the singular FHIR `designation` field, which changed five R4 responses in the corpus.

## Reproduction

Use the [gate](../../tools/gate/README.md) with the matching editions, node dependencies and offline package cache, including the IANA media registry. The JavaScript oracle sets `modules.tx.conceptMapValueSetMatching` to true. The two replay captures use separate fresh JS processes. The Rust captures share one server across R4 and R5. Official runs use validator 7.0.6 with `--tight`. The local run includes the `capture`, `jsofficial`, `rsverify`, `pin.py`, `cx.py` and `bench.py` scripts.

## Gate results

| Official suite | Passed | Failed | Skipped |
| --- | ---: | ---: | ---: |
| Rust R4 | 2,214 | 8 | 25 |
| JS R4 | 2,213 | 9 | 25 |
| Rust R5 | 2,231 | 8 | 8 |
| JS R5 | 2,229 | 10 | 8 |

These are the validator's totals. The gate's name-keyed comparison collapses three repeated names on each release. Both servers passed all 11 supplement-scope tests on both releases. The eight Rust failures per release also fail in JavaScript and were present in the previous Rust gate. They are `bugs/cpt-100`, `bugs/sct-ver` and six ecosystem cases involving Estonia. Rust also passes `ecosystem-ch-in` on both releases and R5 `UCUM/expand-ucum-canonical` (upstream #516). Both R5 ConceptMap matching cases pass in the updated JS configuration.

| Serial replay | Calls | Equal after normalization | Metadata differences | Other differences | Rust elapsed | JS elapsed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| R4 | 3,534 | 3,491 | 40 | 3 | 1.78 s | 10.92 s |
| R5 | 206 | 203 | 3 | 0 | 0.15 s | 2.49 s |

The three remaining R4 expansion differences are calls 511, 787 and 2923. Against the previous Rust capture, the five R4 translations changed to match JS and R5 had no normalized body changes. Timings exclude startup and are single observations on a shared machine. The Rust server reused its package store. The JS processes rebuilt package caches. The timing ratios should not be extrapolated to other traffic or startup.

The final local baselines are `replay/jsnew-r{4,5}/p1`, `replay/gate-choices-r{4,5}/p1`, `official/js` and `official/choices`. The targeted HTTP checks compared codes, issue ids, validation results, messages and displays. All five display probes agreed, and 32 of 36 other probes agreed on those fields. The four exceptions are the malformed inputs described above.

## Warm request timings

The local `stable.py` runner compared the format-only build with the final build on sct-test over loopback. It pinned the client to CPU 5 and servers to CPUs 3 and 4, alternated startup order and used eight processes per build in succession. Each process discarded 40 warmups and measured 400 serial requests per operation. The table shows median / p95 microseconds from 3,200 observations per cell.

| Operation | Format-only | Final |
| --- | ---: | ---: |
| Validate concept is-a | 440 / 537 | 445 / 529 |
| Expand concept is-a | 453 / 537 | 453 / 545 |
| Expand ECL refinement | 468 / 570 | 469 / 558 |
| Expand concrete strength | 340 / 414 | 356 / 456 |

Median latency changed by about 1% or less for equivalent answers. The concrete filter previously returned zero matches and now returns the correct concept, so the last row includes different response work. Shorter unpinned trials varied enough to reverse the direction of the validation result.
