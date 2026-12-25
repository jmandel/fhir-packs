# Where validation spends time hashing

Follow-up to the [edition traversal measurements](coding-resolution-517.md). The [local run](../../../.agent-scratch/fhirsmith-next/runs/hashing-e78f9f5/) contains the manifest, build checksum, logs and caller counts. The service under test is Rust `e78f9f5`.

## Attribution method

The earlier profile's 10.75% was the self share of one SipHash write symbol. An optimized build also inlines hashing into callers. This run uses a release build with frame pointers and debug line tables to identify the source lines that requested the hash.

The [runner](../../tools/measure/hash_profile.py) samples user CPU across the server threads at 1,987 Hz with Linux perf. It uses the executable's load address and LLVM's inline frames, counting each sample once if the sampled instruction is in SipHash. The initial five runs retained eight application locations. The installed control, deeper repeats and checked-in runner retain up to 24 locations from the leaf outward. Library frames before the first application frame distinguish JSON map operations from direct hashing in the server. Counts are CPU samples, not invocation counts. A sample in a JSON lookup initiated by the catalog is still a JSON lookup.

Run from the repository root with `TMPDIR` and `CARGO_TARGET_DIR` in disk-backed scratch. Build with `CARGO_PROFILE_RELEASE_DEBUG=1 RUSTFLAGS="-C force-frame-pointers=yes" cargo build --release --locked --bin fhirsmith-next`. Use an idle R5 server with sct-test-20250909 and the same minimal manifest as the previous experiment. Pin the server to CPU 4 and the client to CPU 2.

```sh
taskset -c 2 python3 tools/measure/hash_profile.py "$pid" "$port" "$out" \
    flat-one flat-32 imports-32 stored-32 batch-inherited
```

The flat workload supplies a complete CodeSystem and an inline whole-system ValueSet. The import and stored cases use the same 32 distinct codings. The batch sends 32 SNOMED validations against an inherited disease filter. To run `installed-32`, install the exact CodeSystem from the `flat-32` request as a manifest R5 resource, then restart and use that case name. It drops only the `tx-resource` parameter. This changes the input size and resource resolution path together.

## Results

Each case ran 8,000 measured requests after 20 warmups. The runner checked expected validation flags and compared every response byte with the initial response for that case. Separate calls with the installed and supplied CodeSystem returned identical bytes. This experiment did not rerun the JS oracle.

| Case | SipHash samples / user CPU samples | Share |
| --- | ---: | ---: |
| flat-one | 94 / 1,671 | 5.63% |
| flat-32 | 1,682 / 7,038 | 23.90% |
| imports-32 | 2,325 / 11,508 | 20.20% |
| stored-32 | 1,865 / 10,492 | 17.78% |
| installed-32 | 1,032 / 5,200 | 19.85% |
| batch-inherited | 1,604 / 13,017 | 12.32% |

For flat-32 the first application frame breaks down as follows. Locations refer to e78f9f5.

| Caller | SipHash samples | Share of all user CPU samples |
| --- | ---: | ---: |
| Supplied resource by type and URL, lazy.rs L372 | 739 | 10.50% |
| Installed candidates by type and URL, resolve.rs L59 | 269 | 3.82% |
| JSON reads of supplements, content and implicitRules, resolve.rs L111,169,211 and modifiers.rs L155 | 358 | 5.09% |
| Other JSON | 262 | 3.72% |
| Remaining callers | 54 | 0.77% |

The two catalog index probes account for 60% of the hashing. The supplied lookup disappears in installed-32, where the installed probe accounts for 5.10% of all samples. The SNOMED batch has a different profile. JSON accounts for 1,015 of its 1,604 hashing samples and the installed probe for just 0.95% of all samples.

## Why the catalog keeps getting queried

Repeat with `--requests 11000 flat-32 concept-32-4-unique`. Count each SipHash sample once per row if its stack includes the indicated location. Rows overlap because edition map discovery resolves versions.

| Path | 32 distinct codes (9,055 samples) | Four codes repeated across 32 codings (5,461 samples) |
| --- | ---: | ---: |
| All SipHash | 2,116 (23.37%) | 1,064 (19.48%) |
| Version selection or modifier checks, resolve.rs L1287–1288 | 1,204 (13.30%) | 628 (11.50%) |
| Edition map discovery, translate.rs L2242 | 532 (5.88%) | 546 (10.00%) |

Every edition map hashing sample in these repeats passed through [check_codings_diagnostics](../../src/engine/validate/request.rs#L3148). The loop groups destinations but still calls [statements](../../src/engine/translate.rs#L2173) for each source coding. With one group of 32 codings this means 32 discoveries for the same system pair, even when no maps apply. [edition_maps](../../src/catalog/edition_maps.rs#L175) checks both directions. The source code first matters for the subsequent translation lookup. The installed control also spent 256 of 5,200 samples (4.92%) hashing in edition map discovery.

## Next experiment

Reuse edition map discovery within one diagnostic check, keyed by source system, optional source version and full destination canonical. Include empty results. Keep same-system maps, per-code translations, error propagation and diagnostic order intact. This requires no startup index or cross-request state. Test positive and empty maps, mixed versions, both directions and duplicate codings. Compare normal release CPU per request and latency against e78f9f5 with identical bodies, then rerun parity. Sample shares alone cannot predict speedup.

A second experiment could reuse the base resource selected during version resolution for modifier checks when the effective version and supplement scope agree. Measure that separately. Both changes would avoid repeated work beyond hashing while retaining the standard hasher.
