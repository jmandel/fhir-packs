# Wave 5A · cold validation and verified SQLite reads

## What changed

* The validator requests a CodeSystem declaration. For stored systems it gets a header with `content=not-present`, so the terminology service handles concept questions. The full resource API, supplements and in-memory concept trees retain their prior behavior.
* A live stack trace found an independent full read. Compiling a ValueSet calls `View::pick_version` and checks even the other systems for unknown modifiers. The declaration change alone left US Core at **8,098** tx-support reads. The runner now remembers negative scans of normalized `p_source.json` for large stored systems by exact signed `entry.source_sha`. A source change or a modifier key anywhere takes the original path. Implicit rules and supplement checks still run.
* FHIRPath enumerates specializations, including base links. Directory fields cannot determine abstract flags or complete ancestry. The runner reuses the native validator outline codec for exact SHA-256 matches on package JSON and source. It pins bases against the selected entries at mount. Full definitions still load for snapshots and other consumers. Both caches miss safely on new releases. They contain no input cases, expected answers or URL rules.
* SQZ retains the authenticated spine (up to 128 pages per file), up to 64 authenticated proof groups per index, and up to 16 MiB of decoded frames across handles. Every newly fetched frame still gets checked. No leaf, schema or wire changes.

### Regeneration

The prepared files are derived build inputs. Recreate them when changing the converter, outline codec or catalog. Run from the repository root with the local builder inventory and unpacked SQLite leaves. Omit `UPDATE_OUTLINES` to check a matching inventory without rewriting. The test compares all prepared outlines against the normal fully pinned reader. Missing cache entries cost CPU and bytes only.

```sh
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
OUTLINE_CATALOG="$PWD/cli/.sqz-stage" UPDATE_OUTLINES=1 cargo test --manifest-path crates/wasm-runner/Cargo.toml --lib compare_with_full_definitions
cargo build --release --target wasm32-unknown-unknown --manifest-path crates/wasm-runner/Cargo.toml
cd crates/wasm-runner/target/wasm32-unknown-unknown/release
BINARYEN_CORES=4 wasm-opt -O3 --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-multivalue --enable-reference-types --strip-debug --strip-producers fhir_wasm_sqlite_runner.wasm -o fhir-validator.wasm
brotli -9 -f -k fhir-validator.wasm
```

## Measurements

Wave 2 → Wave 5A. CLI `openPack`, empty SDK cache, fixed clock 1798148444, same staged snapshot, isolated test heads. First validation excludes open and compilation. Median of three alternating runs per engine, each with a fresh process for the four inputs in order. Warm time uses the sixth sorted observation of ten per run. Counts include open through first validation. Peak is WASM linear memory after warm repeats. Loopback GETs include metadata but exclude engine delivery. SQZ bytes are reported separately by the SDK. These are local measurements, not estimates of mobile latency.

* US Core 8.0.1, `condition-valid`, `us-core-condition-encounter-diagnosis|8.0.1`, `sct-us-20260901`.
* IPS 2.0.0, `ips-bundle`. AU Core 2.0.0, `au-patient`. CARIN BB 2.2.0, first staged ExplanationOfBenefit (Professional NonClinician Basis). No optional editions on these three. IPS and CARIN were already incomplete in this configuration.

The frozen catalog snapshot was `97f3df38acf7b19897fd0cc1de6f5251f658f79b72ebee6ad0490ca7cc40e7d0`. Binaryen 134. The release comparison includes the build profile change, so timing differences cannot be attributed solely to source changes. Node on a shared machine. Treat wall times as samples, especially warm calls below 10 ms.

| Engine | SHA-256 | Raw bytes | Brotli 9 |
|---|---|---:|---:|
| Wave 2 | `8bdabdd82f71906f9d3cf84f78fd98c86082ed7837e99275ab9f4bbe4a566609` | 16,047,517 | 4,315,094 |
| Wave 5A | `e7e29fdee5fcdb4fa253df67b0494842dedff31aa5e7ea2465e7d115f1c139e0` | 19,361,993 | 5,757,718 |

ABI 2, zero WASI, five env functions (`read_at`, `now_ms`, `sleep_us`, `tz_offset`, `random_fill`). No name section. The extra 1,442,624 compressed engine bytes offset part of the pack savings on first use. With a cold Brotli engine and the measured HTTP bodies, US Core saves 3,722,007 bytes and IPS costs 132,719 additional bytes. With the engine cached, all four pack transfers shrink. The SDK replay also carries about 7 MB per run outside SQZ. Its uncached registry traffic is a separate optimization.

| Input | Cold ms | Warm ms | Lazy reads | Lazy bytes | xRead calls | xRead bytes | Peak MiB |
|---|---:|---:|---:|---:|---:|---:|---:|
| US Core | 800.23 → 406.35 | 2.53 → 3.02 | 150 → 26 | 7681746 → 510191 | 10694 → 798 | 43706720 → 3172704 | 121.625 → 51.6875 |
| IPS | 501.80 → 207.73 | 12.72 → 10.09 | 162 → 66 | 11842675 → 6393120 | 3340 → 1971 | 13636684 → 8029260 | 78.0625 → 56.4375 |
| AU Core | 368.18 → 60.28 | 4.59 → 3.49 | 158 → 34 | 8628099 → 1368033 | 2585 → 748 | 10520228 → 2995876 | 65.875 → 43.375 |
| CARIN | 936.63 → 342.72 | 18.69 → 13.70 | 182 → 72 | 10548035 → 3543341 | 13051 → 3213 | 53325028 → 13028580 | 140 → 89.75 |

| Input | SQZ bytes | All HTTP body bytes | GETs | Verified frames |
|---|---:|---:|---:|---:|
| US Core | 10890748 → 5726117 | 17963330 → 12798699 | 319 → 187 | 1524 → 202 |
| IPS | 5998135 → 4688230 | 13070717 → 11760812 | 163 → 132 | 523 → 269 |
| AU Core | 6870152 → 4278065 | 13942734 → 11350647 | 179 → 115 | 439 → 159 |
| CARIN | 14224968 → 9445528 | 21297550 → 16518110 | 370 → 253 | 1835 → 495 |

## Per-handle counts through first validation

| Input | Handle | Identity | Verified frames | xRead calls | xRead bytes |
|---|---:|---|---:|---:|---:|
| US Core | 1 | hl7.terminology.r4 | 17 → 11 | 43 → 43 | 164140 → 164140 |
| US Core | 2 | hl7.fhir.uv.extensions.r4 | 6 → 6 | 26 → 26 | 102500 → 102500 |
| US Core | 3 | hl7.terminology.r4 | 19 → 17 | 75 → 75 | 299208 → 299208 |
| US Core | 4 | hl7.fhir.uv.extensions.r4 | 5 → 5 | 24 → 24 | 94308 → 94308 |
| US Core | 5 | us.nlm.vsac | 20 → 20 | 88 → 88 | 352456 → 352456 |
| US Core | 6 | hl7.fhir.us.core | 12 → 12 | 61 → 61 | 241864 → 241864 |
| US Core | 7 | hl7.fhir.uv.smart-app-launch | 3 → 3 | 6 → 6 | 20580 → 20580 |
| US Core | 8 | us.cdc.phinvads | 5 → 5 | 20 → 20 | 73928 → 73928 |
| US Core | 9 | hl7.fhir.uv.sdc | 6 → 6 | 29 → 29 | 110792 → 110792 |
| US Core | 10 | hl7.fhir.r4.core | 334 → 59 | 2104 → 289 | 8605996 → 1171756 |
| US Core | 11 | http://snomed.info/sct | 76 → 53 | 120 → 120 | 479532 → 479532 |
| US Core | 12 | fhir.dicom | 0 → 0 | 0 → 0 | 0 → 0 |
| US Core | 13 | ihe.formatcode.fhir | 0 → 0 | 0 → 0 | 0 → 0 |
| US Core | 14 | fhir.tx.support | 1021 → 5 | 8098 → 17 | 33161416 → 61640 |
| US Core | 15 | fhir.tx.state | 0 → 0 | 0 → 0 | 0 → 0 |
| IPS | 1 | hl7.fhir.uv.extensions.r4 | 6 → 6 | 26 → 26 | 102500 → 102500 |
| IPS | 2 | hl7.fhir.uv.ipa | 3 → 3 | 7 → 7 | 24676 → 24676 |
| IPS | 3 | hl7.fhir.uv.smart-app-launch | 3 → 3 | 5 → 5 | 16484 → 16484 |
| IPS | 4 | hl7.fhir.uv.ips | 139 → 94 | 1056 → 1056 | 4317384 → 4317384 |
| IPS | 5 | hl7.terminology.r4 | 5 → 5 | 19 → 19 | 73828 → 73828 |
| IPS | 6 | hl7.fhir.r4.core | 344 → 141 | 2143 → 774 | 8769736 → 3162312 |
| IPS | 7 | hl7.terminology.r4 | 23 → 17 | 84 → 84 | 332076 → 332076 |
| IPS | 8 | fhir.dicom | 0 → 0 | 0 → 0 | 0 → 0 |
| IPS | 9 | ihe.formatcode.fhir | 0 → 0 | 0 → 0 | 0 → 0 |
| IPS | 10 | fhir.tx.support | 0 → 0 | 0 → 0 | 0 → 0 |
| IPS | 11 | fhir.tx.state | 0 → 0 | 0 → 0 | 0 → 0 |
| AU Core | 1 | hl7.terminology.r4 | 5 → 5 | 19 → 19 | 73828 → 73828 |
| AU Core | 2 | hl7.fhir.uv.extensions.r4 | 9 → 9 | 36 → 36 | 139464 → 139464 |
| AU Core | 3 | hl7.fhir.uv.ipa | 3 → 3 | 7 → 7 | 24676 → 24676 |
| AU Core | 4 | hl7.fhir.uv.smart-app-launch | 3 → 3 | 5 → 5 | 16484 → 16484 |
| AU Core | 5 | hl7.fhir.uv.extensions.r4 | 5 → 5 | 24 → 24 | 94308 → 94308 |
| AU Core | 6 | hl7.fhir.au.base | 33 → 33 | 175 → 175 | 708808 → 708808 |
| AU Core | 7 | hl7.fhir.au.core | 12 → 12 | 79 → 79 | 315592 → 315592 |
| AU Core | 8 | hl7.terminology.r4 | 10 → 10 | 33 → 33 | 127176 → 127176 |
| AU Core | 9 | hl7.fhir.uv.smart-app-launch | 3 → 3 | 6 → 6 | 20580 → 20580 |
| AU Core | 10 | hl7.terminology.r4 | 24 → 22 | 102 → 102 | 409800 → 409800 |
| AU Core | 11 | hl7.fhir.r4.core | 332 → 54 | 2099 → 262 | 8589512 → 1065160 |
| AU Core | 12 | fhir.dicom | 0 → 0 | 0 → 0 | 0 → 0 |
| AU Core | 13 | ihe.formatcode.fhir | 0 → 0 | 0 → 0 | 0 → 0 |
| AU Core | 14 | fhir.tx.support | 0 → 0 | 0 → 0 | 0 → 0 |
| AU Core | 15 | fhir.tx.state | 0 → 0 | 0 → 0 | 0 → 0 |
| CARIN | 1 | hl7.fhir.us.core | 5 → 5 | 18 → 18 | 69732 → 69732 |
| CARIN | 2 | hl7.terminology.r4 | 28 → 22 | 85 → 85 | 336172 → 336172 |
| CARIN | 3 | hl7.fhir.uv.extensions.r4 | 6 → 6 | 26 → 26 | 102500 → 102500 |
| CARIN | 4 | ihe.formatcode.fhir | 3 → 3 | 5 → 5 | 16484 → 16484 |
| CARIN | 5 | hl7.fhir.uv.extensions.r4 | 4 → 4 | 23 → 23 | 90212 → 90212 |
| CARIN | 6 | us.nlm.vsac | 21 → 20 | 103 → 103 | 413896 → 413896 |
| CARIN | 7 | hl7.fhir.uv.smart-app-launch | 3 → 3 | 5 → 5 | 16484 → 16484 |
| CARIN | 8 | hl7.fhir.uv.extensions.r4 | 5 → 5 | 24 → 24 | 94308 → 94308 |
| CARIN | 9 | us.nlm.vsac | 10 → 10 | 57 → 57 | 225480 → 225480 |
| CARIN | 10 | hl7.fhir.us.core.v610 | 3 → 3 | 5 → 5 | 16484 → 16484 |
| CARIN | 11 | hl7.fhir.uv.bulkdata | 3 → 3 | 5 → 5 | 16484 → 16484 |
| CARIN | 12 | us.nlm.vsac | 11 → 11 | 78 → 78 | 315492 → 315492 |
| CARIN | 13 | hl7.terminology.r4 | 34 → 27 | 127 → 127 | 508204 → 508204 |
| CARIN | 14 | hl7.fhir.us.carin-bb | 96 → 60 | 615 → 615 | 2511048 → 2511048 |
| CARIN | 15 | hl7.terminology.r4 | 15 → 9 | 40 → 40 | 151852 → 151852 |
| CARIN | 16 | hl7.fhir.uv.smart-app-launch | 3 → 3 | 5 → 5 | 16484 → 16484 |
| CARIN | 17 | us.cdc.phinvads | 4 → 4 | 12 → 12 | 45156 → 45156 |
| CARIN | 18 | hl7.fhir.us.core | 6 → 6 | 31 → 31 | 118984 → 118984 |
| CARIN | 19 | hl7.fhir.uv.sdc | 4 → 4 | 16 → 16 | 61540 → 61540 |
| CARIN | 20 | hl7.fhir.r4.core | 358 → 93 | 2220 → 463 | 9085128 → 1888456 |
| CARIN | 21 | fhir.dicom | 0 → 0 | 0 → 0 | 0 → 0 |
| CARIN | 22 | ihe.formatcode.fhir | 0 → 0 | 0 → 0 | 0 → 0 |
| CARIN | 23 | fhir.tx.support | 1213 → 194 | 9551 → 1470 | 39112904 → 6013128 |
| CARIN | 24 | fhir.tx.state | 0 → 0 | 0 → 0 | 0 → 0 |

## Regression checks

Against both the original Wave 2 results and a replay on this snapshot, all 137 dev and 112 sealed hillclimb-v2 rows matched by case and tier. Zero changes to issue multisets, verdicts, completeness or runtime gaps. The sealed split was evaluated only in aggregate. Both runs checked cold vs warm consistency and the same frozen Java and native oracles.

| Metric | Dev | Sealed v2 |
|---|---:|---:|
| Native exact | 72/80 → 72/80 | 69/80 → 69/80 |
| Java exact | 67/80 → 67/80 | 65/80 → 65/80 |
| Pack-only false passes vs Java | 0 → 0 | 0 → 0 |
| Refinement violations | 0/38 → 0/38 | 0/32 → 0/32 |
| Median peak linear bytes | 79,888,384 → 63,373,312 | 77,299,712 → 58,294,272 |
| Median GETs | 547.5 → 429.5 | 501 → 383 |
| Median response bytes | 26,166,071.5 → 22,426,946.5 | 24,536,968.5 → 21,281,629 |
| Median warm p95 ms | 9.885 → 8.035 | 7.2 → 5.83 |

The absolute gates still return nonzero. Dev sharpness detects 16 of 17 negative controls. Sealed pack soundness has one false failure against native. Sealed safety has four Java false passes shared with native and one possible false failure. These all predate Wave 5A. The comparisons do not establish universal parity.

The four pack workspaces passed 30 tests total (9 trust, 3 compose, 2 builder, 16 runner), including the live M1 WASM round trip and both Rust matrices. The CLI regression script passed. The vendored terminology workspace passed 773 library and 9 binary tests, 48 ignored. Its standalone allocator checks required the vendored jemalloc settings. The vendored validator passed 384 library tests and one doctest, three ignored. Its separate validate binary test target cannot compile in this checkout because tests/support/library.rs and tests/support/packages.rs are absent. No stubs or gate changes were used.
