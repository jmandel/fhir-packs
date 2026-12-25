# Wave 8A.2 • FHIRSQZ2 wire budget and ABI 3 handoff

**0/249 paired regressions** against both Wave 7A and 8A.1. Each of the 17 diverse cases used fewer SQZ bytes than either prior run. Total payload fell 30.4% from 8A.1 while total GETs rose 3.3%. All warm runs made zero extra SQZ GETs.

| Metric across 17 cases | Wave 7A | Wave 8A.1 | Wave 8A.2 |
|---|---:|---:|---:|
| Median open GETs | 34 | 11 | 11 |
| Median open bytes | 2,370,927 | 2,105,302 | 1,215,925 |
| Median total GETs | 139 | 71 | 72 |
| Median total bytes | 4,216,026 | 4,629,930 | 3,005,540 |
| Sum GETs | 2,352 | 1,561 | 1,612 |
| Sum bytes | 71,465,098 | 71,701,854 | 49,872,758 |
| Median validation xReads | 764 | 263 | 263 |
| Median open CPU ms | 553.9 | 253.5 | 259.0 |
| Median cold CPU ms | 98.9 | 102.1 | 82.3 |
| Median warm CPU ms | 2.26 | 1.99 | 2.41 |
| Median peak linear MiB | 51.9 | 48.3 | 47.8 |
| Engine decoded bytes | 14,730,274 | 14,252,000 | 14,250,698 |
| Engine Brotli-9 bytes | 4,902,041 | 4,539,935 | 4,542,653 |

## Build decision

- Use Binaryen 134 `-Os` after Cargo `wasm-small`. Engine SHA-256 `c53c4897ebecc98e45298bbf3c7db198858aa42c408c1c07e8b395de5d6dd346` in `dist/engine/<sha>/`. Brotli round trip and final rebuild matched. ABI 3, 49 exports, zero WASI and six env imports • read_at, read_pair, now_ms, random_fill, sleep_us, tz_offset.
- Same 32-page catalog for the engine A/B. Compile is median process CPU in seven alternating fresh Node processes per engine, file already read. Open is median offline main-thread CPU across 17 cases. Binaryen saves 1,908,173 decoded bytes and 17.9 ms on open. Cargo alone saves 205,023 transferred bytes with Brotli.

| Engine | Decoded B | Brotli-9 B | Compile CPU ms | Open CPU ms | Cold ms | Warm ms |
|---|---:|---:|---:|---:|---:|---:|
| Cargo | 16,158,871 | 4,337,630 | 104.092 | 279.9 | 89.4 | 2.31 |
| Binaryen | 14,250,698 | 4,542,653 | 95.907 | 262.0 | 85.7 | 1.99 |

## Package projection and spine

Removed Row.sha after checking the remaining fields against graph, loader, hydration and prefetch consumers. WASM checks authenticated frames and the exact body length. Direct native SQLite keeps the SHA check. Both entry.source_sha and manifest.source_sha remain in SQLite. Readers and package projections must roll together because the binary row layout changed. Use the new sqz2-projection-v2 builder stamp and rebuild packages before publication.

Package roots exclude the projected directory, graph, manifest and cold search tables and their indexes. Prioritize hot body, terminology and membership roots before breadth-first descent. Clinical editions retain 192 pages and all 19 SQZ objects are byte-identical. **24 pages** costs two more GETs total than 32 and saves 485,684 bytes.

| Package pages | Median GETs | Median B | Total GETs | Total B | Concurrent pairs |
|---|---:|---:|---:|---:|---:|
| 24 | 72 | 3005540 | 1612 | 49872758 | 168 |
| 32 | 72 | 3054791 | 1610 | 50358442 | 167 |
| 48 | 72 | 3163487 | 1601 | 51429462 | 165 |

Section 1 includes the 128-byte header. Section 2 is prefixBytes minus metaBytes, including frame lengths, authentication index and spine. Wave 7A had a single prefix. All figures are bytes per object.

| Package | 7A prefix | 8A.1 S1 | 8A.1 S2 | 8A.2 S1 | 8A.2 S2 | Prefix saved |
|---|---:|---:|---:|---:|---:|---:|
| hl7.fhir.r4.core#4.0.1 | 183814 | 504321 | 269842 | 338528 | 113215 | 322420 |
| hl7.terminology.r4#3.1.0 | 202984 | 281929 | 303724 | 136149 | 128573 | 320931 |
| hl7.terminology.r4#5.0.0 | 207086 | 285582 | 307873 | 138211 | 131393 | 323851 |
| hl7.terminology.r4#5.5.0 | 214094 | 289461 | 316916 | 140809 | 138168 | 327400 |
| hl7.terminology.r4#6.1.0 | 221374 | 293487 | 321880 | 143808 | 140918 | 330641 |
| hl7.terminology.r4#6.2.0 | 221689 | 294080 | 323409 | 144225 | 141891 | 331373 |
| hl7.terminology.r4#6.3.0 | 227044 | 297720 | 320915 | 146179 | 143652 | 328804 |
| hl7.terminology.r4#6.5.0 | 226000 | 299106 | 321682 | 146777 | 144763 | 329248 |
| hl7.terminology.r4#7.0.0 | 224067 | 280996 | 317821 | 137126 | 142062 | 319629 |
| hl7.terminology.r4#7.0.1 | 223984 | 280965 | 318422 | 137097 | 141765 | 320525 |
| hl7.terminology.r4#7.1.0 | 220999 | 281379 | 314184 | 137275 | 141044 | 317244 |
| hl7.terminology.r4#7.2.0 | 225508 | 285848 | 320042 | 139853 | 142702 | 323335 |
| hl7.terminology.r4#7.3.0 | 225650 | 286721 | 315362 | 140406 | 140858 | 320819 |
| hl7.terminology.r4#7.4.0 | 223433 | 289113 | 320462 | 141872 | 142005 | 325698 |
| hl7.terminology.r4#7.5.0 | 223312 | 289803 | 322368 | 142353 | 142113 | 327705 |

## Catalog and verification

- Local disposable signing authority. Snapshot `66fb6b31ffd434f3e97d09ad20fa7c8afd0eee7ede75a8f39d4431a8066f3ed1` covers 66 IDs, 119 ready versions, ambient terminology and 19 clinical editions. Recovered 122 SQLite package inputs by SHA-256, regenerated metadata and spines, reused unchanged compressed frame bodies and checked R4 Core byte-for-byte against full encoding for all three caps. All 141 raw database hashes match 8A.1.
- Optional sourceSha is absent from every new descriptor. The signed descriptor digest, fileSha, SQZ SHA-256 and root remain. CI build IDs read the manifest digest prefix. Registry measured 358,267 → 347,092 raw and 44,111 → 39,063 Brotli-9 bytes. UI measured 57,654 → 57,652 and 8,812 → 8,814. One Bulk Data title changed with descriptor ordering. Systems and version associations matched.
- **Projection only** for the full registry. Of 1,763 previous descriptors, 1,759 are reachable. Applying the 8A.1 compact fields to those same rows with metaBytes 32768 and family mask 482 gives 2,442,940 raw and 446,233 Brotli-9 bytes. Omitting sourceSha gives **2,303,979 raw and 378,729 Brotli-9**. Actual rebuilt coordinates, masks and descriptor hashes will differ.
- Dev 137/137 and sealed hillclimb-v2 112/112 matched both candidates on fingerprint, tier, issue multiset, result, completeness, gaps, exactness and false-pass/fail classification. Ten warm consistency checks per row included runtime gaps. Sealed results used aggregates only.
- Absolute gate failures remain unchanged. Dev sharpness and sealed pack soundness and safety remain red. The sealed official comparison still counts four shared false passes, zero pack-only false passes and one possible false fail.
- 33 Rust tests passed, including live WASM, tamper, cap and optional digest checks. Whole-catalog verification passed for 141 objects. Both CLI tests passed for ZIP and shared directory. All 17 diverse issue multisets and completeness flags matched Wave 7A replay and 8A.1 across offline and Range runs.

## Diverse cases • Wave 7A → Wave 8A.1 → Wave 8A.2

Loopback Range counts SQZ response bodies only. Offline CPU uses the same harness with performance.now replaced by thread CPU time. JIT and host load affect timing. Wave 7A used a larger registry. Warm median increased by 0.42 ms from 8A.1.

| Case | GETs | Bytes | Open ms | Cold ms | Warm ms | Linear MiB |
|---|---:|---:|---:|---:|---:|---:|
| core-r4-patient | 43 → 21 → 21 | 1511579 → 1262849 → 790574 | 880.8 → 383.1 → 414.7 | 135.8 → 139.8 → 138.8 | 1.21 → 1.31 → 1.18 | 32.3 → 29.9 → 29 |
| core-r4-loinc-obs | 104 → 82 → 86 | 2431647 → 2575559 → 1956871 | 507.3 → 254.4 → 266.5 | 141.2 → 123.4 → 134.2 | 1.95 → 1.47 → 1.73 | 32.3 → 35.8 → 34.4 |
| uscore-condition | 154 → 115 → 118 | 4698383 → 5099762 → 3475372 | 579.2 → 254.7 → 259.2 | 98.9 → 102.1 → 89.3 | 1.69 → 1.37 → 1.5 | 51.8 → 48.3 → 47.7 |
| uscore-lab-loinc | 147 → 102 → 106 | 4456420 → 4681592 → 3302479 | 542.1 → 228 → 259 | 83.7 → 83.2 → 77.8 | 1.99 → 1.97 → 1.99 | 51.9 → 48.3 → 47.8 |
| uscore-med-rxnorm | 97 → 52 → 61 | 3678719 → 4037750 → 2653215 | 553.9 → 218.3 → 256 | 57.4 → 54.9 → 45.8 | 1.32 → 0.99 → 1.45 | 51.9 → 48.3 → 47.8 |
| uscore-xml-patient | 120 → 56 → 58 | 3720289 → 3383765 → 2127925 | 545.2 → 252.4 → 247.8 | 83.9 → 69.8 → 61.2 | 4.81 → 3.92 → 4.95 | 51.9 → 48.3 → 47.8 |
| uscore-invalid | 106 → 68 → 71 | 4216026 → 4629930 → 3005540 | 546.4 → 245.7 → 243.9 | 67 → 61.5 → 60.3 | 2.1 → 1.9 → 1.98 | 51.8 → 48.3 → 47.7 |
| carin-eob | 207 → 128 → 135 | 6606281 → 7765744 → 4776262 | 756.1 → 405.1 → 407.7 | 175.5 → 186.1 → 137.6 | 8.94 → 7.94 → 8.88 | 89.9 → 100.6 → 99.8 |
| mcode-cancer | 207 → 162 → 168 | 5632504 → 6016365 → 4165487 | 605.3 → 287 → 285.9 | 103.4 → 112.6 → 86.5 | 1.99 → 1.93 → 1.98 | 60.6 → 59.5 → 58.9 |
| eu-lab-report | 148 → 71 → 72 | 6069567 → 4720336 → 3262471 | 743.6 → 371.2 → 379.2 | 86.1 → 67.1 → 55.4 | 3.83 → 3.47 → 3.77 | 72 → 69.8 → 68.6 |
| qicore-condition | 177 → 117 → 121 | 5793939 → 5979117 → 4015919 | 637.1 → 298.4 → 343.3 | 102.4 → 108.1 → 82.3 | 3.56 → 2.98 → 3.26 | 63.1 → 64.1 → 63.5 |
| ips-bundle | 293 → 266 → 268 | 5864654 → 6203762 → 5378628 | 448.4 → 221.3 → 182.7 | 307.2 → 294.6 → 258.4 | 13.76 → 11.86 → 12.61 | 63.1 → 68.9 → 67.3 |
| aucore-patient | 81 → 51 → 51 | 3114438 → 2692500 → 1818969 | 477.5 → 198.7 → 214.5 | 61.4 → 46.7 → 41.1 | 2.25 → 1.97 → 1.98 | 43.5 → 37.4 → 36.8 |
| chcore-medreq | 186 → 129 → 134 | 5733576 → 5726855 → 4145733 | 731.5 → 342.6 → 383.9 | 147.1 → 148.3 → 113.6 | 8 → 6.93 → 7.26 | 65.8 → 60.8 → 60.1 |
| debasis-coverage | 97 → 48 → 48 | 2440935 → 2220029 → 1518566 | 407.8 → 169.4 → 172.5 | 91.1 → 82 → 71.8 | 12.76 → 12.27 → 12.58 | 34.3 → 33.9 → 32.3 |
| sdc-qr-22k | 139 → 70 → 71 | 4149408 → 3740189 → 2679740 | 582 → 253.5 → 250.6 | 120 → 113.1 → 93.9 | 8.25 → 5.97 → 8.58 | 58.5 → 53.4 → 52.8 |
| core-r5-patient | 46 → 23 → 23 | 1346733 → 965750 → 799007 | 440.3 → 146.8 → 201.1 | 35 → 33.8 → 28.9 | 2.26 → 1.99 → 2.41 | 29.1 → 23.7 → 23.4 |

## Five resources on one US Core mount

Open CPU ms 549.9 → 264.7 → 242.1. Peak linear MiB 58.9 → 69.3 → 66.

| Type | First ms | Repeat ms |
|---|---:|---:|
| Patient | 103.1 → 99.7 → 76.7 | 10.89 → 8.25 → 7.81 |
| Observation | 34.9 → 38.6 → 36.3 | 2.25 → 1.82 → 1.87 |
| Condition | 42.9 → 45.7 → 38.1 | 1.89 → 1.9 → 1.98 |
| MedicationRequest | 55.1 → 52.3 → 48.4 | 7.63 → 6.88 → 7.85 |
| DiagnosticReport | 26.9 → 23.2 → 23.3 | 3.03 → 1.95 → 2.88 |

## Host handoff

- Use trust epoch `sqz-2` and `fhir-registry/2`. Preserve exact descriptor JSON field order when passing bytes to the composer. Omitted default source kind means `tree-v1`. Default capabilities are the package format, CS importer 11, VS importer 4 and compose graph 1. The UI sidecar maps titles by package row, and externalSystems by version row into its systems dictionary. Mask bit i corresponds to the ith distinct edition system sorted by UTF-8 bytes, with aliases sharing the bit. CLI uses no UI sidecar.
- Fetch exactly [0, metaBytes) for graph packages and selected editions. Bind ambient slots lazily. The signed header commits to both sections. Verification of [metaBytes, prefixBytes) is deferred. The R4 Patient CLI test opened with zero SQLite VFS reads. Body hints are enclosing frame intervals after VACUUM. Counts use u32 to accommodate large overflow extents.
- `wasm_plan_prefetch(resource, profile)` returns 1 with a JSON array in LAST_OUT. After warming an index range call `wasm_prefetch_index(handle)` (1 on success), then repeat the plan for exact encoded frame offsets. Subtract cached bytes and cap the entire burst at 48 requests and 2 MiB, eight concurrent. The JSON/XML scan skips inputs over 4 MiB and limits individual body predictions to 32 frames. Every missed prediction can fall through to ordinary verified reads. Node SDK callers can await `pack.validateAsync(resource, options)` or use synchronous `pack.validate`.
- `read_pair(h, proofOff, proofPtr, proofLen, frameOff, framePtr, frameLen)` returns 0 only after both buffers are populated. Validate independent 206 responses and exact Content-Range. The 17-case run recorded 168 concurrent pairs. Serialized 80 ms projections overstate latency.

## Reproduction

- Reproduce from the repository root with `export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4`, then use the following local commands.

```sh
C="$PWD/.fhirpack/wave8a/catalog"
W="$PWD/dist/engine/c53c4897ebecc98e45298bbf3c7db198858aa42c408c1c07e8b395de5d6dd346/fhir-validator.wasm"
M1_WASM="$W" cargo test --locked -p pack-trust -p pack-compose -p pack-builder -p fhir-wasm-sqlite-runner
target/release/pack-verify --dir "$C" --trust-store "$C/stage-trust.json"
FHIRPACK_TEST_CATALOG="$C" FHIRPACK_TEST_ENGINE="$W" FHIRPACK_TEST_TRUST="$C/stage-trust.json" node --test cli/test/cli.test.mjs
node scripts/bench-diverse.mjs --mode both --catalog "$C" --engine "$W" --trust "$C/stage-trust.json" --warm 9
```
