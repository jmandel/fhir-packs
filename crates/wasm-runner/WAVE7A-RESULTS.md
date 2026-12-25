# Wave 7A — engine reuse and verified frame caching

**Zero paired clinical regressions across 249 rows.** The original 16-case median warm main-thread CPU fell from 4.63 to 3.56 ms (−23%). All 17 cases and all five batch repeats improved in that CPU sample. The 1.2–1.5 ms target remains unmet. IPS reached 13.76 ms, CH 8.00 ms, DE 12.76 ms and SDC 8.25 ms, all still above target.

Wall time was much noisier. Median warm validation fell from 9.31 to 8.46 ms and cold rose from 235.8 to 240.1 ms. DE and the batch Patient repeat got slower on the wall clock. The distinct R5 case required five more GETs despite saving 0.185 MiB. Splitting around already cached ranges can trade extra requests for fewer bytes. Recheck timings on a quiet host before making latency claims.

## Build and scope

Same signed sequence-3 snapshot `45c0b1d89169670660c9ac90afe15597339be95b2feae24d4b5eaa9cf3764b4d`, unchanged SQZ files, isolated test heads and trust stores. No publication or head edits.

| Build | Decoded bytes | Brotli-9 bytes |
|---|---:|---:|
| Wave 6A monorepo | 16,628,415 | 4,694,786 |
| Wave 7A fat LTO, without wasm-opt | 16,641,486 | 4,700,849 |
| Wave 7A fat LTO, Binaryen 134 -Os | 14,730,274 | 4,902,041 |

- Before SHA-256 `ea23ae73701ff04f850fb8fe89caa8e4a0f4357348bb3acfd812dd3bf9d73cc7`.
- Tested candidate SHA-256 `026b439e6e7832283cc49f5d7f31ab9a7ac02b4ad8f54dedc33409525fb13847`. Use `bash scripts/build-wasm.sh dist/engine` with Binaryen 134 available. Check the digest before signing. ABI 2 has 47 exports and five env function imports (`now_ms`, `random_fill`, `read_at`, `sleep_us`, `tz_offset`), zero WASI.
- Raw size fell 11.4%. Brotli grew 4.4%, missing the 3.85 MiB target. The no-Binaryen fallback produces a distinct pin, `bfd395c82cf050ba23b9713e9931889bad7dc8f6e218e2bad193548f38ca7925`. Only the optimized candidate ran the full gates.
- Mocked R2 transfer verified decoded bytes and headers for both JSON objects. Registry 7,071,852 → 519,702 bytes and canonicals 6,197,530 → 414,526 bytes. These are local measurements. Immutable keys already present on R2 are skipped. Existing clients need a new snapshot to benefit. The benchmark uses uncompressed local JSON.

## Implementation

- One validator per mounted definition generation. Report boundaries reset deprecation notices. Changing the clock invalidates the validator. Profile selection is per call, settings and language per mount.
- Count every observation of missing evidence, even duplicate witnesses. Keep affected results and subsequent local fallback answers provisional for the remainder of the report. Reset provisional and unsupported-system state together, preserving independent proven answers. An earlier epoch-only implementation lost a warning identifier and a gap on warm validation. The regression check compares exact runtime gap lists on every repeat.
- Cache successful atomic link point evaluations per edition, including negative answers. Bound to 8,192 entries and 256-byte values. Convert Parameters directly between Node and Value.
- Reuse parsed packages and ordinal maps for unchanged slots. `Context::grow` with `load_package` would ignore an existing VID. Inserting a RID can renumber routes, so rebuild the affected package and context-dependent validator on discovery.
- A byte-accounted 32 MiB indexed LRU serves verified frames. The CLI shares a 48 MiB encoded-range budget across handles, with per-handle sorted intervals. Every frame still passes WASM authentication.

## Verification

- 988 active Rust tests passed. ECL 12, runner 18 plus one isolated clock test, builder 2, compose 3, trust 9, fhirsmith-next 558, validator 385. The latter two libraries ignored 49 and 1 respectively.
- The validator tests switch profiles, check expression reuse and repeated deprecation notices. An isolated process changes the clock across two resource types and checks FHIRPath today(). A WASM A/B/A check alternates profiles and clocks, including missing evidence. The optimizer-free build matched the exact optimizer input after the native-test configuration fix.
- Both CLI integration tests passed, including offline replay, tamper checks and shared folder round trips. A separate deterministic 2,500-read overlap test verified no duplicate interval fetches and 48 MiB eviction across handles.
- Ran eval-gate run and compare on dev and hillclimb-v2 with isolated roots. The paired comparison used fresh runs of both engines on the same snapshot, separate from the gate's historical reference. An in-memory test hook additionally checked exact ordered runtime gaps on every one of ten repeats per row. Zero changes to issue multisets, outcomes, tiers, completeness or runtime gaps across 137 dev and 112 sealed rows. Sealed results are aggregates only.
- Absolute results are unchanged. Dev native exact 72/80 and Java exact 67/80, sharpness remains red. Sealed native exact 69/80 and Java exact 65/80, four shared Java false passes, zero pack-only false passes and one possible false failure. Sealed safety and pack soundness remain red. Memory, parity and refinement passed on both splits.

## Benchmark protocol

Ran `node scripts/bench-diverse.mjs --mode both` against each pinned engine and its own CLI on the same local catalog. The original 16 are summarized with the harness's upper median, with R5 shown separately. All values run from baseline to candidate.

- **Wall time** uses per-field medians of three offline passes per arm in alternating order, five warm validations per case per pass. Each batch repeat is one second traversal in a shared mount. Linear memory is sampled WASM capacity after first validation or batch, not peak process RSS.
- **Range** uses the paired loopback runs. Transfer comprises SQZ bodies only. The 80 ms column is the harness's serial model, not observed mobile latency. All 17 cases made zero warm SQZ requests. Across the 16, cold requests fell 2,377 → 2,306 (−3.0%) and bytes 75,334,310 → 70,118,365 (−6.9%). This does not eliminate serial remote reads.
- **CPU** was measured separately due to severe contention (load over 50 on 12 logical CPUs). An isolated Node import hook replaced benchmark timestamps with `process.threadCpuUsage()` user plus system time. One offline pass per arm with 15 warm evaluations per case excludes descheduling and other threads. It is a diagnostic, not end-user latency.

### Offline wall time, Range and shared-mount batch

| Case | Open ms | Cold ms | Warm ms | xReads | Linear MiB |
|---|---:|---:|---:|---:|---:|
| core-r4-patient | 1914.3 → 1823.2 | 209 → 364.2 | 3.63 → 5.45 | 359 → 359 | 32.3 → 32.3 |
| core-r4-loinc-obs | 1101 → 1346.3 | 279 → 301 | 3.82 → 3.74 | 479 → 479 | 32.3 → 32.3 |
| uscore-condition | 1283.5 → 1308.8 | 235.8 → 288.5 | 3.69 → 6.08 | 735 → 735 | 51.8 → 51.8 |
| uscore-lab-loinc | 1200.4 → 1331.1 | 225.2 → 199.9 | 7.12 → 5.26 | 799 → 799 | 51.9 → 51.9 |
| uscore-med-rxnorm | 1288.9 → 1368.4 | 107.4 → 78.4 | 3.88 → 1.78 | 704 → 704 | 51.9 → 51.9 |
| uscore-xml-patient | 1244 → 1193.5 | 214.8 → 218.2 | 14.69 → 14.83 | 764 → 764 | 51.9 → 51.9 |
| uscore-invalid | 1473.3 → 1117.6 | 173.7 → 233.7 | 9.31 → 4.14 | 690 → 690 | 51.8 → 51.8 |
| carin-eob | 1646.6 → 1488.9 | 405.7 → 355.6 | 27.85 → 17.73 | 1797 → 1797 | 89.9 → 89.9 |
| mcode-cancer | 1321.2 → 1317.2 | 263.9 → 240.1 | 7.09 → 5.4 | 990 → 990 | 60.6 → 60.6 |
| eu-lab-report | 1535.3 → 1606.3 | 174.4 → 161.5 | 9.08 → 8.46 | 1104 → 1104 | 72 → 72 |
| qicore-condition | 1457.9 → 1250.1 | 265.7 → 218.2 | 12.15 → 8.74 | 922 → 922 | 63.1 → 63.1 |
| ips-bundle | 1047.8 → 942.2 | 722.9 → 715.4 | 59.97 → 37.85 | 2030 → 2030 | 63.1 → 63.1 |
| aucore-patient | 1081.5 → 1065.4 | 145.7 → 102 | 6.93 → 3.8 | 697 → 697 | 43.5 → 43.5 |
| chcore-medreq | 1468.2 → 1681.5 | 302.5 → 289.7 | 31.12 → 14.67 | 1302 → 1302 | 65.8 → 65.8 |
| debasis-coverage | 864.6 → 924.6 | 221.2 → 198.1 | 29.93 → 41.6 | 624 → 624 | 34.3 → 34.3 |
| sdc-qr-22k | 1351.2 → 1263.8 | 349 → 299.1 | 23.16 → 18.52 | 1090 → 1090 | 58.5 → 58.5 |
| **16 median** | 1321.2 → 1317.2 | 235.8 → 240.1 | 9.31 → 8.46 | 799 → 799 | 51.9 → 51.9 |
| core-r5-patient | 985.8 → 889 | 111.8 → 79 | 7.04 → 3.97 | 328 → 328 | 29.1 → 29.1 |

| Case | Open GET | Validate GET | Total GET | SQZ MiB | 80 ms model s |
|---|---:|---:|---:|---:|---:|
| core-r4-patient | 14 → 12 | 29 → 31 | 43 → 43 | 1.521 → 1.442 | 3.6 → 3.6 |
| core-r4-loinc-obs | 14 → 12 | 90 → 92 | 104 → 104 | 2.399 → 2.319 | 8.6 → 8.7 |
| uscore-condition | 39 → 34 | 120 → 120 | 159 → 154 | 4.676 → 4.481 | 13.3 → 12.9 |
| uscore-lab-loinc | 39 → 34 | 113 → 113 | 152 → 147 | 4.543 → 4.25 | 12.5 → 12.3 |
| uscore-med-rxnorm | 39 → 34 | 63 → 63 | 102 → 97 | 3.743 → 3.508 | 8.5 → 8 |
| uscore-xml-patient | 39 → 34 | 86 → 86 | 125 → 120 | 3.915 → 3.548 | 10.4 → 10 |
| uscore-invalid | 39 → 34 | 72 → 72 | 111 → 106 | 4.216 → 4.021 | 9.1 → 8.9 |
| carin-eob | 76 → 69 | 138 → 138 | 214 → 207 | 6.661 → 6.3 | 17.7 → 17.3 |
| mcode-cancer | 48 → 44 | 163 → 163 | 211 → 207 | 5.618 → 5.372 | 17.3 → 17.2 |
| eu-lab-report | 61 → 53 | 96 → 95 | 157 → 148 | 6.043 → 5.788 | 13 → 12.3 |
| qicore-condition | 52 → 46 | 131 → 131 | 183 → 177 | 5.753 → 5.526 | 15 → 14.6 |
| ips-bundle | 24 → 20 | 274 → 273 | 298 → 293 | 6.891 → 5.593 | 24.9 → 25.2 |
| aucore-patient | 34 → 28 | 53 → 53 | 87 → 81 | 3.23 → 2.97 | 7.2 → 6.8 |
| chcore-medreq | 52 → 47 | 140 → 139 | 192 → 186 | 5.903 → 5.468 | 15.8 → 15.8 |
| debasis-coverage | 20 → 17 | 78 → 80 | 98 → 97 | 2.592 → 2.328 | 8.2 → 8.1 |
| sdc-qr-22k | 44 → 38 | 97 → 101 | 141 → 139 | 4.14 → 3.957 | 11.6 → 11.7 |
| **16 median** | 39 → 34 | 97 → 101 | 152 → 147 | 4.543 → 4.25 | 12.5 → 12.3 |
| core-r5-patient | 7 → 10 | 34 → 36 | 41 → 46 | 1.469 → 1.284 | 3.4 → 3.9 |

| Batch | First ms | Repeat ms |
|---|---:|---:|
| Patient | 266.2 → 220.3 | 19.69 → 20.29 |
| Observation | 72.3 → 45.5 | 6.04 → 2.27 |
| Condition | 67.1 → 58 | 10.1 → 2.87 |
| MedicationRequest | 99.6 → 81.2 | 22.28 → 7.77 |
| DiagnosticReport | 57.4 → 49.7 | 5.38 → 3.18 |

Batch open 1181.4 → 1149.9 ms. Linear memory 58.9 → 58.9 MiB.

### Main-thread CPU diagnostic, milliseconds

| Case | Open ms | Cold ms | Warm ms | xReads | Linear MiB |
|---|---:|---:|---:|---:|---:|
| core-r4-patient | 882.1 → 880.8 | 118.7 → 135.8 | 2.06 → 1.21 | 359 → 359 | 32.3 → 32.3 |
| core-r4-loinc-obs | 525.8 → 507.3 | 141.2 → 141.2 | 2.52 → 1.95 | 479 → 479 | 32.3 → 32.3 |
| uscore-condition | 619.5 → 579.2 | 103.6 → 98.9 | 2.25 → 1.69 | 735 → 735 | 51.8 → 51.8 |
| uscore-lab-loinc | 605.9 → 542.1 | 97.3 → 83.7 | 2.8 → 1.99 | 799 → 799 | 51.9 → 51.9 |
| uscore-med-rxnorm | 571.3 → 553.9 | 63.1 → 57.4 | 2.29 → 1.32 | 704 → 704 | 51.9 → 51.9 |
| uscore-xml-patient | 569.3 → 545.2 | 93.1 → 83.9 | 7.04 → 4.81 | 764 → 764 | 51.9 → 51.9 |
| uscore-invalid | 581.4 → 546.4 | 72 → 67 | 3.89 → 2.1 | 690 → 690 | 51.8 → 51.8 |
| carin-eob | 810.3 → 756.1 | 185.9 → 175.5 | 11.23 → 8.94 | 1797 → 1797 | 89.9 → 89.9 |
| mcode-cancer | 628.3 → 605.3 | 114.7 → 103.4 | 2.95 → 1.99 | 990 → 990 | 60.6 → 60.6 |
| eu-lab-report | 758.9 → 743.6 | 88.3 → 86.1 | 4.63 → 3.83 | 1104 → 1104 | 72 → 72 |
| qicore-condition | 634.3 → 637.1 | 113.5 → 102.4 | 4.86 → 3.56 | 922 → 922 | 63.1 → 63.1 |
| ips-bundle | 464.3 → 448.4 | 325.9 → 307.2 | 27.03 → 13.76 | 2030 → 2030 | 63.1 → 63.1 |
| aucore-patient | 516.2 → 477.5 | 61.9 → 61.4 | 3.19 → 2.25 | 697 → 697 | 43.5 → 43.5 |
| chcore-medreq | 734.3 → 731.5 | 158.9 → 147.1 | 21.04 → 8 | 1302 → 1302 | 65.8 → 65.8 |
| debasis-coverage | 421.2 → 407.8 | 95.4 → 91.1 | 16.05 → 12.76 | 624 → 624 | 34.3 → 34.3 |
| sdc-qr-22k | 589.6 → 582 | 134.4 → 120 | 10.01 → 8.25 | 1090 → 1090 | 58.5 → 58.5 |
| **16 median** | 605.9 → 579.2 | 113.5 → 102.4 | 4.63 → 3.56 | 799 → 799 | 51.9 → 51.9 |
| core-r5-patient | 431 → 440.3 | 39.6 → 35 | 2.76 → 2.26 | 328 → 328 | 29.1 → 29.1 |

| Batch | First ms | Repeat ms |
|---|---:|---:|
| Patient | 109.3 → 103.1 | 11.56 → 10.89 |
| Observation | 36.9 → 34.9 | 3.07 → 2.25 |
| Condition | 45.9 → 42.9 | 2.32 → 1.89 |
| MedicationRequest | 60.2 → 55.1 | 8.93 → 7.63 |
| DiagnosticReport | 30.6 → 26.9 | 3.99 → 3.03 |

Batch CPU open 550.5 → 549.9 ms. Linear memory 58.9 → 58.9 MiB.
