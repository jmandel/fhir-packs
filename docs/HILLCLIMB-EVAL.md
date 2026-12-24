# Replaying the Java issue and pack refinement gates

Run from the repository root with Node 26, Java 17 and the local FHIR package cache. Keep the entire audit directory private. Reuse the same manifests and controlled Java results across candidates. Once individual holdout cases are inspected, retire that holdout.

```bash
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
export VALIDATOR_JAR=/home/jmandel/hobby/ehi-to-fhir/tools/validator_cli.jar
export AUDIT_DIR="$(mktemp -d)" JOBS=3 EVAL_JOBS=2
cargo build --locked --manifest-path vendor/fhir-validator/Cargo.toml --bin validate
bash scripts/build-wasm.sh "$AUDIT_DIR/engine"
wasm="$PWD/crates/wasm-runner/target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm"
for split in dev holdout; do
  node scripts/eval-gate.mjs freeze --split "$split"
  node scripts/eval-gate.mjs native --split "$split"
  env -u CANDIDATE node scripts/eval-gate.mjs run --split "$split"
  CANDIDATE="$wasm" node scripts/eval-gate.mjs run --split "$split"
  node scripts/eval-gate.mjs compare --split "$split"
done
CANDIDATE="$wasm" node scripts/eval-regression.mjs
```

* The three-way extension now requires a native reference for each frozen split. See [Static analysis and soundness](STATIC-ANALYSIS-AND-SOUNDNESS.md) for aggregate attribution and additional gates.
* Freeze pins the snapshot, inputs, controlled Java outcomes, JAR digest and evaluation clock. The reference uses the broad suite's loopback adapter and US/international SCT policy. Re-freezing uses live TX and may change the oracle. The test head binds the candidate digest in process. Original snapshot and leaf verification remain active.
* Holdout selection requires a ready R4 package available to Java locally and five sample types. Rank by SHA-256 with seed `hillclimb-v1`, round-robin across US, universal and other guides split at five external systems. Remove duplicate families, names, canonical aliases and input hashes. Preserve the chosen manifest since feeds and the local cache can change.
* One fresh SDK instance per case and tier. Cold GETs and body bytes measure the SDK boundary against a loopback replay origin with upstream cache misses. They exclude the installed engine and HTTP framing. They do not estimate billed R2 operations or public network latency. Ten repeated validations produce warm p50/p95. Linear memory is the WASM high-water mark, excluding JS. Pin worker count and machine load for performance comparisons.
* Full uses the broad edition policy. Compact retains signed SNOMED, LOINC and RxNorm code projections. Sparse adds the actual selectedOnly restriction to Compact. Guides keeps selectedOnly and drops editions. This tests logical availability with verified Range files, without physically punching holes in each SQLite file.
* `before.jsonl` and `after.jsonl` retain evidence. Compare checks fingerprints, measurement fields, engine consistency, ordered rows and fixed denominators, recomputes counts, and emits per-row checks plus `score.json`. Missing data aborts. Exit 1 means a gate failed. Resume interrupted runs with the same worker count and engine.
* Exact comparison retains severity, indexed location, rule/message class and multiplicity. Error/fatal gives I, complete error-free gives V, otherwise U. A Java-pass/WASM-error disagreement blocks promotion pending attribution. This upper bound includes engine differences. U against definitive Java is a resource-level proxy excluding Java passes with missing-definition diagnostics. It cannot prove parity on every internal TX call.
* A control requires a valid anchor, a complete answer and a new Java-matching diagnostic. mCODE's extensible binding produces a warning. Every other mutation requires an error. Adjacent tiers must retain the verdict or give U. AU and IPS also require signed-directory pruning witnesses. A pruned structural dependency currently aborts the speculative validation as incomplete, which can hide independent findings until the missing definition is supplied.

## Sequence 16 run · December 24, 2026

Live engine `1768bf9583e7a604bb7ed82c6cbcca161538a04e779a342b5fd77d6299715e2c` versus `2783cb4524efaeb3b399afe22f36187af7cd47b693ab72568e80dbb34ed8455d` (16,282,681 bytes, Brotli-9 4,399,357 bytes). All four crate test suites passed, 32 tests. Two splits, 568 case/tier executions including the live reference, ten warm repeats each.

| Measure | Dev live | Dev candidate | Holdout live | Holdout candidate |
|---|---:|---:|---:|---:|
| Exact issues / 80 | 51 | 61 | 50 | 64 |
| Unmatched Java / WASM | 26 / 42 | 16 / 30 | 55 / 46 | 22 / 30 |
| False passes / possible false fails | 0 / 7 | 0 / 1 | 2 / 3 | 2 / 1 |
| Incomplete / U | 3 / 1 | 10 / 9 | 8 / 6 | 9 / 7 |
| U vs decisive Java | 0/68 | 5/68 | 2/69 | 2/69 |
| Strict controls | 12/17 | 15/17 | — | — |
| Refinement violations | 7/57 | 1/57 | 4/48 | 2/48 |
| Median / max MiB | 76.22 / 113.25 | 77.34 / 113.94 | 74.59 / 92.94 | 75.59 / 96.56 |
| Median cold response MiB / GETs | 49.83 / 514 | 49.80 / 513.5 | 47.36 / 463 | 47.46 / 463.5 |
| Median cold wall ms | 4724 | 4387 | 4962 | 4239 |
| Median case warm p50 / p95 ms | 3.11 / 4.56 | 3.57 / 6.33 | 2.64 / 4.55 | 2.73 / 4.38 |

**Promotion blocked.** Both splits passed the parity gate only. All 60 previously exact dev results were retained and CRD Patient gained one. The dev safety disagreement is CARIN EOB with unavailable ICD-10-CM. The remaining dev flip is a Swiss allergy guide Condition with an unsupported compact terminology filter. Two strict controls did not qualify, mCODE MedicationRequest missing status and C-CDA Patient typo. Holdout attribution requires retiring this split before inspecting individual results.

The same-language US / AU / IPS Patient A/B gave 77.19 / 75.56 / 72.81 MiB for directory only, 77.63 / 76.13 / 73.13 with extra handles, and 107.19 / 105.56 / 101.88 with eager registration. Directory-only and handles-only deliberately disable fallback. Final sparse and guides-only runs returned all four expected AU and IPS pruning witnesses. CRD Detailed Race accepts 2036-2 and excludes 1002-5.

Interpret timing direction cautiously. Baseline used one lane per split and candidate two, on a shared host while populating replay caches. This full-edition policy mounts ten editions. Java capture logged a transient TX connection timeout on each split. All outcomes were present, and all 80 dev multisets matched the earlier independent controlled capture. The holdout has no second Java capture.
