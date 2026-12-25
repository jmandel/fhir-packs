# Wave 6A · Cross-guide performance

Across the original 16 resource scenarios, total cold SQZ requests fell from 2,956 to 2,377 and encoded bytes from 97,198,739 to 75,334,310. Warm SQZ requests were zero in both runs. Median compose fell from 414.6 to 305.4 ms. The largest gain came from avoiding unrelated edition startup work.

The costs are mixed. Median cold validation rose 7.4 ms and IPS warm rose 6.61 ms. All five batch repeats were slower, even though opening and first Condition validation improved substantially. The paired comparisons showed no clinical output regressions. Keep a separate warm CPU budget for future work and measure the impact of caching repeated point filters. Existing gate failures are listed below.

## What changed

- Strict JSON now borrows unescaped text. The first compose takes ownership of the authenticated Rust snapshot. The additive `wasm_compose_begin_verified(snapshotSha, engineSha, request)` still checks both pins and signer scope. Legacy begin hashes supplied bytes even on a cache hit. No shared mutable registry or cache across instances. Verification still checks strict syntax, types, SHA-256 and signatures. Node also parses the snapshot to select the roots and descriptors.
- The descriptors alone lack aliases, reading rules, language metadata and stored ValueSets. The runner carries **247,493 bytes** of deflated, descriptor-bound catalog inputs derived from all 19 database files. Native SQL and prepared opens use the same template constructor. A reader attaches to verified SQZ only on use. A new descriptor safely takes the existing eager SQL path. This trades engine bytes for fewer synchronous round trips. It is not a fully lazy solution for future editions. A signed opening projection in a future publication schema would move these inputs out of the engine.
- To update this cache, run `cargo run --release --manifest-path crates/wasm-runner/Cargo.toml --example prepare-editions -- SNAPSHOT RAW_CAS > openings.tmp` and replace `crates/wasm-runner/src/loader/editions.bin` only on success. Use an authenticated registry and raw files named by file SHA. The example checks descriptor and file digests, size, page size, system and version. No case names or expected answers are inputs.
- SQL tracing showed that opening LOINC read a 309,595-byte spine, 351,774 bytes for mapping pairs and 139,968 for order probes. The IPS display value “Doc” then drove trigram index probes costing 2,985,891 bytes. A simple forward link filter can compare a single subject’s active target displays with the same SQLite collation, after resolving codes first. Other shapes and expansion keep the full evaluator. The US Lab trace was dominated by startup, item and set pages.
- CARIN reached ICD-10-CM via ordinary fact lookup. For 98,505 concepts, the concept order, children and parents accounted for 686,129, 637,062 and 535,543 encoded bytes. Point lookup now uses the folded key index, preferring exact spelling, and reads the winning node, nesting parent and ordered children. Both paths share fact enrichment. Traversals still use the hierarchy.
- Graph reads are required before the composer knows the selection. The EU cross-version dependency alone used 703,258 encoded graph bytes and 216,639 entry bytes across the trace. Routes lack filenames, lengths, source digests, auxiliary flags and derivation. Skipping those checks or deleting unused-looking dependencies could change validation. Unrouted leaves stay deferred. A compact signed package index is the next opportunity.

## Measurement

Baseline engine `9cacb6977c739f1d42949611b931241df3eb5f8fdfaa1fe534ee29f76237c376`. Both used snapshot `dbaea88d1ee7417888465176d473ab24c2e65363e0adfd72fc4412e91ef9cbbf`. Local test heads and isolated trust stores pin the candidate. No production head changes.

Run `node scripts/bench-diverse.mjs --mode both --catalog DIR --engine WASM --trust TRUST --json results.json`. Five repeats per case. The harness uses the upper middle observation. Maxima are independent per column. R5 is excluded from paired aggregates. Peak reports linear memory after first validation. The Range totals include SQZ open and first validation only, excluding engine and registry downloads. “5G” is a serial projection of 80 ms per GET plus loopback validation time. It excludes open CPU and ignores overlap. Timings are machine-dependent.

| Case | Open ms | Cold ms | Warm ms | xReads | Peak MiB |
|---|---:|---:|---:|---:|---:|
| core-r4-patient | 1036.9 → 965.2 | 119.9 → 129 | 1.45 → 1.88 | 359 → 359 | 32 → 32.8 |
| core-r4-loinc-obs | 721.6 → 604.4 | 130 → 181.8 | 2.48 → 3.4 | 979 → 479 | 34.2 → 32.8 |
| uscore-condition | 760.5 → 709.3 | 94.6 → 125.4 | 2.59 → 2.46 | 791 → 735 | 51.6 → 51.8 |
| uscore-lab-loinc | 732 → 607.9 | 82.9 → 90.5 | 2.72 → 2.88 | 1299 → 799 | 51.6 → 51.9 |
| uscore-med-rxnorm | 708.7 → 628.7 | 53.8 → 63.8 | 1.65 → 2.23 | 761 → 704 | 51.6 → 51.9 |
| uscore-xml-patient | 672.3 → 621 | 86.7 → 103.3 | 6.26 → 6.89 | 764 → 764 | 51.6 → 51.9 |
| uscore-invalid | 757.4 → 625.3 | 74.4 → 76.6 | 3.92 → 4.1 | 746 → 690 | 51.6 → 51.8 |
| carin-eob | 957.7 → 788.7 | 415.4 → 174.8 | 11.47 → 10.17 | 3327 → 1797 | 90.1 → 89.9 |
| mcode-cancer | 806.5 → 631.8 | 104.4 → 111.8 | 2.51 → 2.81 | 1546 → 990 | 60.3 → 60.6 |
| eu-lab-report | 883.2 → 808.7 | 86.1 → 108.6 | 4.8 → 4.78 | 1660 → 1104 | 71.8 → 72 |
| qicore-condition | 808.9 → 676.1 | 104.5 → 101.3 | 4.49 → 4.19 | 978 → 922 | 62.8 → 63.1 |
| ips-bundle | 723.2 → 479.8 | 430.1 → 339.5 | 29.92 → 36.53 | 3157 → 2030 | 67.3 → 63.1 |
| aucore-patient | 683.8 → 534.7 | 51 → 66.1 | 2.19 → 3.19 | 697 → 697 | 43.3 → 43.5 |
| chcore-medreq | 865.5 → 830.7 | 152.4 → 174.9 | 21.95 → 24.79 | 1358 → 1302 | 65.5 → 65.8 |
| debasis-coverage | 603.3 → 534.2 | 89.9 → 110.3 | 15.74 → 17.91 | 624 → 624 | 34 → 34.3 |
| sdc-qr-22k | 788.1 → 784.7 | 126.4 → 138.7 | 9.39 → 11.71 | 1090 → 1090 | 58.3 → 58.5 |
| Median | 760.5 → 631.8 | 104.4 → 111.8 | 4.49 → 4.19 | 979 → 799 | 51.6 → 51.9 |
| Max | 1036.9 → 965.2 | 430.1 → 339.5 | 29.92 → 36.53 | 3327 → 2030 | 90.1 → 89.9 |
| R5 Patient (new) | 504.3 | 55.5 | 2.84 | 328 | 29.1 |

| Case | Open GET | Validate GET | Total GET | SQZ MiB | 5G s |
|---|---:|---:|---:|---:|---:|
| core-r4-patient | 14 → 14 | 28 → 29 | 42 → 43 | 1.595 → 1.521 | 3.5 → 3.7 |
| core-r4-loinc-obs | 48 → 14 | 79 → 90 | 127 → 104 | 3.452 → 2.399 | 10.4 → 8.8 |
| uscore-condition | 77 → 39 | 104 → 120 | 181 → 159 | 5.445 → 4.676 | 14.7 → 13.1 |
| uscore-lab-loinc | 83 → 39 | 99 → 113 | 182 → 152 | 5.824 → 4.543 | 14.8 → 12.7 |
| uscore-med-rxnorm | 76 → 39 | 57 → 63 | 133 → 102 | 4.555 → 3.743 | 10.8 → 8.4 |
| uscore-xml-patient | 49 → 39 | 82 → 86 | 131 → 125 | 4.279 → 3.915 | 10.7 → 10.4 |
| uscore-invalid | 77 → 39 | 60 → 72 | 137 → 111 | 4.987 → 4.216 | 11.2 → 9.3 |
| carin-eob | 138 → 76 | 155 → 138 | 293 → 214 | 9.959 → 6.661 | 24.2 → 17.8 |
| mcode-cancer | 128 → 48 | 143 → 163 | 271 → 211 | 7.386 → 5.618 | 22 → 17.5 |
| eu-lab-report | 144 → 61 | 90 → 96 | 234 → 157 | 8.166 → 6.043 | 19.1 → 13 |
| qicore-condition | 94 → 52 | 120 → 131 | 214 → 183 | 6.656 → 5.753 | 17.4 → 15 |
| ips-bundle | 93 → 24 | 358 → 274 | 451 → 298 | 13.054 → 6.891 | 36.8 → 24.6 |
| aucore-patient | 49 → 34 | 53 → 53 | 102 → 87 | 3.839 → 3.23 | 8.3 → 7.1 |
| chcore-medreq | 87 → 52 | 129 → 140 | 216 → 192 | 6.472 → 5.903 | 17.8 → 15.9 |
| debasis-coverage | 21 → 20 | 76 → 78 | 97 → 98 | 2.585 → 2.592 | 8 → 8.1 |
| sdc-qr-22k | 48 → 44 | 97 → 97 | 145 → 141 | 4.441 → 4.14 | 12.1 → 11.5 |
| Median | 77 → 39 | 97 → 97 | 181 → 152 | 5.445 → 4.543 | 14.7 → 12.7 |
| Max | 144 → 76 | 358 → 274 | 451 → 298 | 13.054 → 6.891 | 36.8 → 24.6 |
| R5 Patient (new) | 7 | 34 | 41 | 1.469 | 3.4 |

| Batch | First ms | Repeat ms |
|---|---:|---:|
| Patient | 122.5 → 126.4 | 10.47 → 12.7 |
| Observation | 35.6 → 39.6 | 2.33 → 2.86 |
| Condition | 282.2 → 49.1 | 2.28 → 2.83 |
| MedicationRequest | 56.6 → 75.3 | 7.66 → 9.88 |
| DiagnosticReport | 27.8 → 33.5 | 2.76 → 4.18 |

Batch open 862.3 → 600.4 ms. Peak 87.5 → 58.8 MiB.

## Interpreting the changes

- The primary comparison uses the original CLI implementation from Git for the old engine and the working CLI for the new one, with the same updated harness and current signed snapshot. Each arm ran `--mode both` once. Because concurrent builds affected individual timings, two additional offline passes ran in reverse then forward order. Offline and batch entries are per-field medians of these three observations. The Range columns come from the paired full runs.
- In a separate alternating R4 core instrumented check (one discarded warmup per engine, five repetitions each), snapshot verification inside WASM took 213.978 → 189.588 ms. Compose begin fell from 136.463 to 0.277 ms. Graph provision took 70.545 → 71.929 ms and finish took 95.941 → 96.480 ms. Mount took 70.770 → 73.230 ms. Even the complete verification phase alone, including host work, took 256.490 ms in the candidate. **The sub-250 ms cold-open target was missed.** Reuse the verified instance across resources. Further cold-start work should measure signed snapshot partitioning and graph decoding before changing trust checks.
- LOINC in IPS fell from 175 requests / 6,055,352 bytes to 49 / 727,840. The CARIN support leaf fell from 41 / 2,401,270 to 19 / 347,745. EU Lab fetched zero unused LOINC bytes, down from 1,279,490. The cross-version dependency itself moved from 21 / 1,023,407 to 21 / 1,036,742. The read-ahead window does not solve graph size.
- Deferral moves some requests to validation. It helps total transfer most when the system goes unused. Validation GET median stayed flat, and core Patient and German Coverage each added one total GET. Coverage added 8,018 bytes. Engine transfer is separate, so small savings on an individual case may not repay the larger binary on first visit.

## Correctness and release checks

- `scripts/build-wasm.sh` generated ABI 2, profile wasm-small, 47 exports, five env imports (now_ms, random_fill, read_at, sleep_us, tz_offset), zero WASI. SHA-256 **`29ca33bdb30da0bfef1df29866317e450669bd046c43524dbeecfc8d8d7342a9`**. Raw 16,279,979 → 16,637,257 bytes. Brotli-9 4,432,922 → 4,698,143 bytes (+265,221). Verified by decompressing and comparing. Local files in `crates/wasm-runner/target/wave6a/`.
- Workspace tests passed for pack-trust (9), pack-compose (3), pack-builder (2) and wasm-runner (16). Validator library 384 passed and 1 ignored. Terminology workspace libraries 773 passed and 49 ignored. One of the ignored tests, the new LOINC 2.83 comparison of point membership and whole postings, was also run explicitly and passed. Used an isolated copy of the terminology manifest and lock pointing at vendored sources so Cargo could resolve offline without rewriting the vendor lock.
- R4B 4.3.0 and R5 5.0.0 core Patients both valid and complete. Wrong snapshot pin and wrong engine pin refused before reuse, followed by a successful correct begin. All 19 edition handles had **zero** reads on mount and 4–10 encoded reads each after a negative code probe. This smoke check does not establish exhaustive edition parity.
- `eval-gate.mjs run` and `compare` on both splits. **Zero paired regressions** across 137 dev and 112 sealed rows including controls. No differences in issue multisets, results, tiers, completeness or gaps. Sealed evaluation reviewed in aggregate only.
- Absolute gates still have baseline failures. Dev native exact 72/80, Java exact 67/80, sharpness 16/17. Sealed native exact 69/80, Java exact 65/80, four shared Java false passes, zero pack-only false passes and one possible false failure. Sealed safety and pack soundness remain red. Memory, parity and refinement gates pass on both.

## Wave 6B worker handoff

1. Roll the engine and matching signed head together. Add R4B and R5 to authorized registry and composer release scopes. Keep all pins, signature and release checks. No new imports.
2. After successful snapshot verification prefer `compose_begin_verified(snapshotSha, engineSha, requestJson)` once. For older engines send the original bytes through `compose_begin`. To retry a consumed selection verify again or use the original begin with the pinned bytes.
3. Register all deferred SQZ handles including clinical editions and ambient leaves, without fetching their prefixes. Keep the handles available to the synchronous reader. On a projection miss the engine may need bytes during mount. Support that path even if the intended operation never uses the system.
4. For active graph handles only, schedule up to eight independent cold windows. Request the prefix plus 24 KiB, clipped at EOF. Above 4,096 frames take just the prefix and first 4 KiB proof page. Avoid speculative requests for local or cached prefixes. Serve exact subranges, fetch only a missing suffix on overlap and retain per-frame authentication in WASM.
5. For an adjacent encoded data miss read ahead 64 KiB, growing to 192 KiB after four sequential extents. Proof reads preserve the cursor. Keep telemetry for requested versus transferred bytes and separate open, first use and warm hits. Verify against the same 16 cases and R5, including offline replay and cancellation.
