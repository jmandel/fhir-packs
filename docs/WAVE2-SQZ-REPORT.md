# Wave 2 · SQZ and delegation

**Go for staged integration. Hold publication.** Relative to Wave 1 (`1950a4f`), cold SDK response bodies fell 56.8% on dev and 58.4% on sealed hillclimb-v2. Request counts barely moved. All 249 paired rows retained their issue tuples and completeness. The existing sealed false fail against native Rust remains. No production writes.

## Audit

Frozen manifests, clocks, Java outcomes and tier selections. Rebuilt native Rust against the same terminology service and ran the candidate through the SDK against a loopback Range origin. The sealed split was scored only in aggregate. Each official split has 80 cases. The paired comparison includes all tiers and controls.

| Metric | Dev Wave 1 | Dev Wave 2 | Sealed Wave 1 | Sealed Wave 2 |
|---|---:|---:|---:|---:|
| Cold SDK median body bytes | 52,392,850 | 22,619,151.5 | 50,241,636 | 20,892,231.5 |
| Cold median GETs | 529.5 | 524 | 478.5 | 478.5 |
| Median linear memory, bytes | 81,526,784 | 79,986,688 | 78,872,576 | 77,365,248 |
| Peak linear memory, bytes | 127,008,768 | 150,208,512 | 127,074,304 | 138,739,712 |
| Median warm p95, ms | 10.235 | 5.63 | 7.96 | 4.60 |
| Pack vs native exact | 72 | 72 | 69 | 69 |
| Pack vs native false pass / fail | 0 / 0 | 0 / 0 | 0 / 1 | 0 / 1 |
| Pack vs Java exact | 67 | 67 | 65 | 65 |
| Native vs Java exact | 72 | 72 | 71 | 71 |
| Java false passes shared / pack only | 0 / 0 | 0 / 0 | 4 / 0 | 4 / 0 |

- The byte counts include registry traffic with an empty SDK cache and a local pinned engine. They exclude engine download, transport headers and TLS. These are body counts, not CDN latency predictions.
- Warm figures are medians of case p95s. The first concurrent run during compilation measured 11.515 / 9.265 ms, missing the +1 ms allowance by 0.280 / 0.305 ms. Repeating with three workers, one split at a time, passed against recorded Wave 1. Different machine load precludes a speedup claim.
- Median memory passed 78 MiB at 76.28 / 73.78 MiB. Peaks rose to 143.25 / 132.31 MiB. Linear memory includes allocator high water and SQLite caches, excludes JS. The median budget does not bound every request.
- Zero changes in 137 / 112 paired rows. No flips or refinement violations across 38 / 32 tier pairs. Dev sharpness remains 16/17. Sealed safety and pack soundness remain red, with four shared Java false passes and one native-relative false fail. No sealed examples were used to tune behavior.

## Format decision

Choose **32 KiB** independent raw DEFLATE level 6 frames. Same input bytes at both widths, including 119 package artifacts and 12 untouched terminology databases. All objects fit below 450 MiB. The largest at 32 KiB was NDC at 411,814,575 bytes.

| Artifact | SQLite bytes | 16 KiB SQZ bytes | 32 KiB SQZ bytes |
|---|---:|---:|---:|
| R4 Core 4.0.1 | 63,324,160 | 12,788,473 | 11,383,066 |
| THO 6.3.0 | 91,578,368 | 16,678,234 | 14,819,100 |
| VSAC 0.19.0 | 1,669,545,984 | 213,692,846 | 194,027,981 |
| fhir.tx.support | 357,494,784 | 52,862,791 | 48,822,289 |
| SCT US | 948,609,024 | 328,871,684 | 320,220,714 |
| LOINC 2.83 | 992,493,568 | 395,101,135 | 379,011,671 |
| All 131 files | — | 3,515,598,244 | 3,300,034,897 |

Two public dev probes with ten clinical editions each. One cold run followed by 30 warm validations per cell. All four results valid.

| Probe | Frame KiB | Cold bytes | GETs | MiB | Warm p95 ms |
|---|---:|---:|---:|---:|---:|
| AU Patient | 16 | 25,943,902 | 683 | 76.25 | 8.13 |
| AU Patient | 32 | 24,237,854 | 560 | 75.25 | 10.27 |
| US Condition | 16 | 27,461,737 | 702 | 130.25 | 6.39 |
| US Condition | 32 | 26,223,195 | 599 | 128.56 | 3.10 |

32 KiB wins both cold comparisons and saves 215,563,347 bytes in storage. Warm results are mixed. With 32 KiB, AU still read 6,258,040 encoded bytes for R4, 4,415,466 for NDC and 2,015,020 for ICD-11 MMS. Reducing unnecessary edition opens and root traversal is the next latency opportunity.

## Implementation and trust boundary

- The validator and native CLI share standalone settings, locale, jurisdiction and advisor construction. US remains the native default. Canonical lookup lives in standalone URI handling. The terminology view supplies content/version declarations, with a separate missing-edition check. The native multi-coding path passes the evidence matrix without JSON retries.
- Removed vendor cold-cell compression and point-provider hooks. Resource JSON is plain UTF-8 again. The existing compose graph retains its own wire encoding. The listed table and LOINC optimization remain.
- One public `sqz/<sha256>.sqz` per object. The signed snapshot embeds artifact metadata by descriptor digest. The raw file hash identifies the SQLite image. The encoded SHA-256 identifies the stored file. Range reads authenticate the prefix and compressed frames before inflation.
- The 64-byte header and little-endian u16 lengths commit to offsets. 0xffff denotes raw data. The root is BLAKE3 over header, lengths, BLAKE3 of the inline hash array or top array, and BLAKE3 of the compressed spine. Above 4,096 frames, each top digest covers a 4 KiB block of 128 frame hashes.
- SQLite sees logical offsets and raw size. Host reads address encoded extents. The VFS keeps a 4 MiB decoded frame LRU. The authenticated prefix contains up to 128 candidate 4 KiB pages including page one. Eight are retained per file to control resident memory. This heuristic cannot guarantee single-RTT lookups. The SDK can read ahead 96 KiB on sequential access.
- Offline ZIP and directory verification hash selected files in full. Range verification covers accessed extents. The SDK replays exported locks. The Rust file checker explicitly reports `lockReplayed:false` and checks signed object identity, leaving routing to the composer.

## Reproduction and cutover

The audit used `/tmp/wave2-reg/32768` with snapshot `726ed7677d24bf1918948a7587bf80e2ea3551781bafaa38bd942692d4854568`. The paired stage preserves the previous registry catalog and resource IDs. It migrates existing leaves to plain cells, vacuums and encodes them with the Rust writer. It includes ambient packages, rebuilt SDC and test editions. Only the 131 encoded objects are available. **Do not publish this audit overlay.**

Separately, the current builder compiled a fresh nine-object catalog at `/tmp/wave2-reg/fresh`. Encoded bytes were 11,192,000 for R4, 14,502,853 for THO, 163,261,847 for VSAC, 48,676,241 for tx.support, 1,615,674 for SDC and 1,615,982 for SCT test. The remaining three are ambient dependencies. The Rust checker verified all nine. The fresh layout differs from the paired migration, so rerun the full audit on a clean catalog before rollout.

```sh
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
D=/tmp/wave2-reg
export AUDIT_DIR=$D/audit CANDIDATE=$D/candidate.wasm STAGED_REGISTRY=$D/32768 EVAL_JOBS=3
node scripts/eval-regression.mjs
node scripts/eval-gate.mjs run --split dev
node scripts/eval-gate.mjs compare --split dev
FHIRPACK_TEST_CATALOG=$D/fresh FHIRPACK_TEST_ENGINE=$CANDIDATE FHIRPACK_TEST_TRUST=$D/test-trust.json node --test cli/test/cli.test.mjs
```

- Engine SHA-256 `8bdabdd82f71906f9d3cf84f78fd98c86082ed7837e99275ab9f4bbe4a566609`. Reproduced at 16,047,517 decoded bytes and 4,315,094 Brotli-9 bytes. ABI 2, 46 exports, only env.read_at, now_ms, random_fill, sleep_us and tz_offset. No WASI.
- Rust tests passed 1,184 with 49 ignored. Trust 9, compose 3, builder 2, runner 14, validator 384 and terminology workspace 772. Terminology used the matching manifest and linked vendored sources in a disposable workspace for lock resolution. Includes the evidence matrix, actual WASM composition, archival replay, tamper, corrupt index, paged proof and frame checks.
- SDK regression checks, fresh R4B/R5 certification, network-disabled ZIP validation, capsule replay, modified prefix and changed archive byte tests passed. CLI verified the 15-object AU ZIP with zero HTTP bytes.
- Use `pack-builder leaf --cas CATALOG --pkg ID#VERSION` or `--edition DB`, then sign the registry. Keep `.build` private. The client performs composition and ZIP export. Old builder packaging commands and standalone proof objects are retired. Stage with explicit `--engine`, `--trust-store` and `--catalog-dir` pins. Public defaults still target the previous release. Browser, release workflows, TX sync and live tarball testing require coordinated cutover. No push or R2 operation was performed.
- Net implementation change against Wave 1 is **−5,999 lines** (992 tracked additions, 7,378 deletions, 387 new codec/example lines). Including this report, **−5918 lines**. Excludes parallel browser work.
