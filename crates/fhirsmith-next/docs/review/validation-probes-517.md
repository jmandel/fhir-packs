# Repeated lookups during ValueSet validation

The [previous comparison](exclusion-consistency-517.md) counted outgoing calls with the normal answer cache. Those counts hide repeated checks within a request. To expose them, the [ecosystem test](../../tests/ecosystem/ecosystem_virtual.rs) gives the answer cache a one-byte budget. Registry and capability discovery still work normally.

For a single Estonian include with `concept is-a 282825002`, validate code `49436004`. The provider knows the code but it falls outside the filter.

| Implementation | CodeSystem lookups | ValueSet filter calls |
| --- | ---: | ---: |
| Before | 3 | 4 |
| Reuse membership and filter operand checks | 2 | 3 |
| Also defer inactive checks and skip the final status-only match | 2 | 1 |

The two remaining lookups check the operand and the submitted code. These counts exclude discovery. A warm shared answer cache can already prevent duplicate network requests. The change also avoids constructing those requests, looking them up in the cache and interpreting their responses.

## What changed

* Membership distinguishes an absent code from one that was included and subsequently excluded. Validation can report the correct reason in one pass.
* Compiled validation clauses record whether the provider could check the filter operands. Unknown operands already removed that clause. Fragment and unresolved-provider diagnostics retain the fallback check.
* The check for an inactive concept matching an include runs only when inactivity reporting needs it.
* A successful single include without imports or listed concepts already identifies the source for display projection. Imported, annotated and stored cases retain the existing traversal.
* Canonical status reporting still visits the final clause's metadata. It skips the membership query when there are no imports or later clauses whose status depends on the answer.

There is no new cache, startup work or edition index. The extra state is a boolean on each compiled clause and the membership result for the current code.

## Local measurement

[Local run](../../../.agent-scratch/fhirsmith-next/runs/validation-probes-517/). Both servers use the same Rust workspace, with the four changed server files restored to their pre-optimization contents for the baseline. The [benchmark](../../tools/measure/validation_probes.py) checks complete HTTP response bytes on every call. It uses R5, SNOMED test edition 20250909, a persistent connection per process and one request at a time. Run with the servers' respective ports and Linux process IDs.

```sh
python3 tools/measure/validation_probes.py 19974 19975 --pids "$before" "$after" --blocks 16 --repeats 125
```

The two release builds run twice, switching ports and launch order. Each case has 32 paired blocks in total, 4,000 measured calls to each build. Latency includes local HTTP overhead. CPU is the change in Linux scheduler runtime summed over the server threads. Times are medians of per-block means, in microseconds per request. Percentage changes are medians of paired changes. The last column of each group counts blocks in which the changed server was faster. The eight-include case deliberately repeats a rejected include to expose traversal cost.

| Case | HTTP before | HTTP after | HTTP change | Faster / 32 | CPU before | CPU after | CPU change | Lower / 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| whole | 391.2 | 381.7 | -4.0% | 20 | 251.9 | 238.3 | -8.1% | 24 |
| included | 422.2 | 388.7 | -4.0% | 23 | 273.9 | 248.0 | -4.2% | 23 |
| outside | 472.7 | 445.6 | -6.3% | 26 | 326.2 | 290.9 | -11.4% | 26 |
| excluded | 438.0 | 435.1 | -3.6% | 20 | 302.1 | 289.8 | -5.0% | 22 |
| outside-eight | 728.8 | 631.3 | -15.3% | 30 | 570.0 | 464.2 | -20.3% | 30 |

All 40,000 timed responses matched the warmed baseline byte for byte. The most consistent savings are on rejected filters, especially repeated includes. The smaller differences are sensitive to scheduling and local load. These figures describe this fixture on a shared machine. No throughput or production traffic mix was measured.

## Correctness checks

* Library, core and ecosystem tests passed (521, 96 and 36 respectively), along with 20 targeted validate-code regressions. Clippy passed with warnings denied.
* The requested round-trip checks passed on R4 (233/233) and R5 (246/246), including all 18 versioned cases per release.
* The controlled mixed ecosystem deployment passed 12/12 on both releases. With normal caches the suite made four Estonian lookups and five filter calls per release, the same as before. It made no remote Swiss calls.
* Replay against the saved Rust sync baseline showed zero normalized response differences in 3,534 R4 and 206 R5 requests.

The full official suite at `7c7c7fd9` matched the saved Rust baseline for every ordered (test name, outcome) pair, retaining duplicate names. R4 had 2,214 passes, 25 skips and eight failures. R5 had 2,231 passes, eight skips and eight failures. Both had zero runner errors. The eight known failures per release were six offline Estonian cases, CPT paging and the SNOMED version inventory [described in triage](triage-aad63954.md).
