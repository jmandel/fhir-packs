# Task 259 Track 2: Live End-to-End IG / HL7 Validator Dual-Run Differential Report

## Summary

We built a reproducible live differential harness ([`tools/ig_dual_run.py`](../../tools/ig_dual_run.py)) that runs the HL7 FHIR Validator (`validator_cli.jar` v7.0.6, `-ecosystem n/a`, `-show-message-ids`) twice over the exact same real FHIR IG example and conformance resources — once against the Rust `fhirsmith-next` server and once against the JS FHIRsmith reference server (`task204/js`, `sqlite-v2-format-round2`) configured from identical `editions-r4dev-final/` manifests (29 SQLite terminology editions spanning SNOMED CT, LOINC, RxNorm, CPT, NDC, and ICD-11, plus R4/R5 core and THO 7.5.0). A transparent local HTTP logging proxy sits in front of each `-tx` URL, and each server/IG run uses a fresh isolated `-txCache` directory so caching never bleeds across runs.

Across **5 diverse real IGs spanning FHIR R4 and R5** (**696 resources**, **3,354 live TX HTTP calls** on each server, **0 unmatched requests**):

- The **baseline run** (`server-t258` @ `101668c`) uncovered **4 genuine Rust validation bugs** in `src/engine/validate.rs` (none caught by the recorded replay corpus or the official TxTester suite) causing **31 false `OperationOutcome` issue diffs in US Core 8.0.0**, **16 false `OperationOutcome` issue diffs in IPS 2.0.1**, and **19 TX diffs / 14 false `OperationOutcome` errors & warnings in Genomics Reporting 3.0.0**.
- After applying **4 surgical fixes in `src/engine/validate.rs`** and adding **5 targeted regression tests in `tests/ig_dual_run_fixes.rs`**:
  - **FHIR R5 Core + UV Extensions 5.4.1 & R5 Clinical Examples**: **37 / 37 resources** 100% `OperationOutcome`-identical (`0` issue diffs), **108 / 108 non-metadata TX calls** identical (`0` functional diffs).
  - **US Core 8.0.0**: jumped from **215 / 229 → 228 / 229** `OperationOutcome`-identical resources (**31 / 32** issue diffs eliminated; the 1 remaining warning is Rust correctly honoring `ConceptMap/102|4.0.1`, which JS misses).
  - **IPS 2.0.1**: jumped from **43 / 45 → 44 / 45** `OperationOutcome`-identical resources (**16 / 21** issue diffs eliminated).
  - **Genomics Reporting 3.0.0**: **0 non-HGVS TX diffs** (down from 19) and **0 non-HGVS `OperationOutcome` diffs** (all remaining 263 TX / 31 resource diffs are JS returning HTTP 500 `Non-loopback access disabled` on `http://varnomen.hgvs.org`).
  - **mCODE 4.0.0**: **171 / 180** `OperationOutcome`-identical resources; all 9 differing resources (34 issue diffs) are JS HGVS HTTP 500s (`0` non-HGVS `OperationOutcome` diffs).
  - Overall excluding JS's offline-blocked HGVS 500s: **654 / 656 non-HGVS resources (99.70%)** produce **100% identical `OperationOutcome` validation issues** across all 5 IGs, with **0 remaining Rust bugs**.

---

## Tested IGs & Environment

- **HL7 Validator**: `validator_cli.jar` v7.0.6 (`Git# 86bf796ddc97`), Java 17.0.21.1, `-ecosystem n/a -show-message-ids`, fresh per-server/per-IG `-txCache`, temporary `validator-settings.json` with `{"ssrfProtectionEnabled":false}` for loopback HTTP `-tx`.
- **Rust baseline**: `task147/server-t258` (`main` @ `101668c`, serving `/r4` and `/r5`).
- **Rust fixed**: `fhirsmith-next` built from `task259-ig-dual-run` (`src/engine/validate.rs` fixes).
- **JS reference**: `task204/js` (`sqlite-v2-format-round2`, `1add6c51` baseline / `eb98d1dc` post-fix) via `tools/gate/js405.py` (`JS_RELEASE=r4` for R4 suites, `JS_RELEASE=r5` for R5 suite, offline preloads `loopback-only.cjs`, `js_compat_offline_core.cjs`, `loopback-bind.cjs`).
- **Manifest**: `tools/gate/t1_manifest.py` (`replay` mode) over `editions-r4dev-final/` (29 editions) + R4/R5 core + THO 7.5.0. All transitive IG package dependencies were 100% locally resolved from `~/.fhir/packages/`.

| Suite Key | IG Package(s) & Version | FHIR Release | Resources | Terminologies Exercised |
|---|---|---|---:|---|
| `us-core-8` | `hl7.fhir.us.core#8.0.0` (all examples) | R4 (`4.0.1`) | 229 | SNOMED CT (US + Intl), LOINC, RxNorm, UCUM, ICD-10-CM, CPT, NDC, CVX, BCP-47, ISO 3166, THO, VSAC grouping ValueSets |
| `ips-2` | `hl7.fhir.uv.ips#2.0.1` (all examples) | R4 (`4.0.1`) | 45 | SNOMED CT, LOINC, UCUM, ATC, CVX, ICD-10, RxNorm, BCP-47 (`en-GB`, `en-NZ`, `fr-LU`), ISO 3166, THO |
| `mcode-4` | `hl7.fhir.us.mcode#4.0.0` (all examples) | R4 (`4.0.1`) | 180 | SNOMED CT, LOINC, RxNorm, UCUM, ICD-10-CM, HGVS, BCP-47, THO, VSAC ValueSets |
| `genomics-3` | `hl7.fhir.uv.genomics-reporting#3.0.0` (all examples) | R4 (`4.0.1`) | 205 | LOINC, HGVS, SNOMED CT, UCUM, RxNorm, ICD-10, HGNC (`genenames.org`), IMGT/HLA, BCP-47, THO |
| `r5-extensions-clinical` | `hl7.fhir.uv.extensions#5.4.1` + `hl7.terminology.r5#7.5.0` (12 official `fhir-test-cases/r5` clinical/terminology instances + 25 R5 extension conformance resources) | R5 (`5.0.0`) | 37 | SNOMED CT, LOINC, RxNorm, UCUM, BCP-47, THO R5, R5 extensions (`$validate-code`, `$lookup`, `$batch-validate-code`, `$subsumes`, ValueSet search) |
| **Total** | **5 real IGs / packages (R4 + R5)** | **R4 + R5** | **696** | **All major clinical terminologies + IG ValueSets/profiles** |

*(A pre-run pilot on `hl7.fhir.uv.ipa#1.1.0` — 16 resources, 65 TX calls — also yielded 16/16 OO equal and 63/63 non-metadata TX calls equal.)*

---

## Results: Before Fix (`server-t258`) vs. After Fix (`task259-ig-dual-run`)

### `OperationOutcome` Validation Issue Parity

| Suite | Resources | Baseline Equal Resources (Issue Diffs) | Post-Fix Equal Resources (Issue Diffs) | Post-Fix Non-HGVS Equal Resources (Issue Diffs) |
|---|---:|---:|---:|---:|
| `us-core-8` | 229 | 215 / 229 (32) | **228 / 229 (1)** | **228 / 229 (1)** |
| `ips-2` | 45 | 43 / 45 (21) | **44 / 45 (5)** | **44 / 45 (5)** |
| `mcode-4` | 180 | 171 / 180 (34) | **171 / 180 (34)** | **171 / 171 (0)** |
| `genomics-3` | 205 | 173 / 205 (243) | **174 / 205 (255)** | **174 / 174 (0)** |
| `r5-extensions-clinical` | 37 | 37 / 37 (0) | **37 / 37 (0)** | **37 / 37 (0)** |
| **Total** | **696** | **639 / 696 (330)** | **654 / 696 (295)** | **654 / 656 (6)** |

### TX HTTP Request & Normalized Response Parity

Every single IG run produced **exact 1:1 request sequence parity** (`0` Rust-only requests, `0` JS-only requests) across all **3,354 TX HTTP calls**.

| Suite | TX Calls (Rust / JS) | Metadata Calls | Baseline Equal / Func Diffs | Post-Fix Equal / Func Diffs | Post-Fix JS HGVS 500s | Post-Fix Non-HGVS Func Diffs |
|---|---:|---:|---:|---:|---:|---:|
| `us-core-8` | 909 / 909 | 2 | 869 / 38 | **886 / 21** | 0 | 21 *(0 `result` diffs)* |
| `ips-2` | 452 / 452 | 2 | 444 / 6 | **445 / 5** | 0 | 5 *(4 display + 1 `fr-LU`)* |
| `mcode-4` | 813 / 813 | 2 | 753 / 58 | **753 / 58** | 42 | 16 *(0 `result` diffs)* |
| `genomics-3` | 1,070 / 1,070 | 2 | 786 / 282 | **805 / 263** | 263 | **0** |
| `r5-extensions-clinical` | 110 / 110 | 2 | 108 / 0 | **108 / 0** | 0 | **0** |
| **Total** | **3,354 / 3,354** | **10** | **2,960 / 384** | **2,997 / 347** | **305** | **42** |

---

## Genuine Rust Bugs Discovered & Fixed (`src/engine/validate.rs`)

All 4 bugs were isolated via proxy-captured TX traffic, verified directly against `task204/js/tx/workers/validate.js`, fixed surgically in `src/engine/validate.rs`, and covered by 5 new regression tests in `tests/ig_dual_run_fixes.rs`:

1. **Grouping ValueSets (`compose.include[].valueSet`) lost child CodeSystem versions (`src/engine/validate.rs`, `collect_system_clauses`)**:
   - *Root cause*: `applicable_clause` only inspected top-level `node.includes` and did not recurse into `clause.imports`. For VSAC grouping ValueSets in US Core 8.0.0 (`2.16.840.1.113762.1.4.1099.30`, `1267.31`, `1267.6`) that import child ValueSets explicitly pinning SNOMED CT US Edition (`http://snomed.info/sct/731000124108/version/20250301`), `declared_version` evaluated to `None`. The validator's default `system-version` parameter (`http://snomed.info/sct|http://snomed.info/sct/900000000000207008`, International Edition) therefore overrode the child ValueSet's explicit US Edition version, flipping valid codings from `result: true` to `result: false` with bogus `VALUESET_VALUE_MISMATCH_CHANGED` errors.
   - *Fix*: Added recursive `collect_system_clauses()` over `node.includes` and `clause.imports` so nested explicit `declared_version` values take precedence over default `system-version`.

2. **Spurious `VALUESET_VALUE_MISMATCH_CHANGED` on codings whose CodeSystem is not included in the ValueSet (`src/engine/validate.rs`, `has_system_in_vs`)**:
   - *Root cause*: In multi-coding `CodeableConcept`s (e.g., US Core Location `v3-RoleCode#HOSP` + `snomed|.../731000124108#22232009` validated against `v3-ServiceDeliveryLocationRoleType`, or LOINC `48332-1` + SNOMED validated against a LOINC-only ValueSet `1267.13`), Rust still applied `system-version` and emitted an error-severity `VALUESET_VALUE_MISMATCH_CHANGED` ("resulting from the version '' in the ValueSet include") even though the ValueSet had **no include clause for SNOMED at all**. That error flipped the entire `CodeableConcept` from `result: true` to `result: false`.
   - *Fix*: Computed `has_system_in_vs` from `applicable_clause` and `node.stored`; when false, look up the coding in its own `supplied_version` and suppress `VALUESET_VALUE_MISMATCH*` (matching `validate.js` where `determineVersion` only runs for matching compose includes).

3. **Spurious `Unknown_Code_in_Version` when a version-mismatched code exists in the coding's own stated version (`src/engine/validate.rs`)**:
   - *Root cause*: For SNOMED US-only extension codes (`454381000124105`, `467771000124109`) validated against unversioned SNOMED ValueSets under `system-version: International`, Rust already looked up the code in the coding's own stated version (`731000124108`) and found it, yet still emitted `Unknown_Code_in_Version` for the International edition. JS (`validate.js:1232`) looks up the fallback coding in `c.version` and reports only membership failure + `VALUESET_VALUE_MISMATCH_CHANGED`.
   - *Fix*: When `checked.unknown_in_version` is set (non-whole-system includes where JS `checkConceptSet` does not emit `Unknown_Code_in_Version`), a `VALUESET_VALUE_MISMATCH*` problem is already recorded, and the code exists in `supplied_version`, report `outside` (not-in-ValueSet) without adding `Unknown_Code_in_Version`.

4. **`CodeSystem/$validate-code` checked missing `code` before unknown CodeSystem (`src/engine/validate.rs`) + non-member `INACTIVE_DISPLAY_FOUND`**:
   - *Root cause (Genomics, 19 TX calls / 14 OO diffs)*: When a `Coding` had a `system` (`http://www.genenames.org` or `http://www.ebi.ac.uk/ipd/imgt/hla|3.23`) with no `code`, Rust returned warning `"Coding has no code for system ..."` without `x-caused-by-unknown-system`, causing the HL7 validator to emit both an `error/code-invalid` and a `warning`. JS (`handleCodeSystemInner`) resolves the named CodeSystem first and returns `UNKNOWN_CODESYSTEM` / `UNKNOWN_CODESYSTEM_VERSION_NONE` + `x-caused-by-unknown-system` (so the validator emits a single `warning/not-found`).
   - *Root cause (IPS, `medication-uv-ips`)*: For non-member codings (`checked.outside == true`), JS (`validate.js:1371`) runs display verification with `activeOnly = false` and does not emit `INACTIVE_DISPLAY_FOUND`. Rust emitted `error/invalid` `INACTIVE_DISPLAY_FOUND` on non-member `snomed#412588001` (`Cimicifuga racemosa extract (substance)`).
   - *Fix*: On `CodeSystem/$validate-code` with missing `code`, check `view.version(s, supplied_ver)` first and delegate `404` to `unknown_code_system()`; suppress `inactive_display` and `retired_display` errors when `checked.outside` is true.

---

## Classification of All Remaining Post-Fix Diffs (Zero Rust Bugs)

Every single one of the **347 remaining TX functional diffs** and **42 remaining differing resources** falls into one of 4 well-understood, non-Rust-bug categories:

1. **JS Offline Preload Blocks HGVS (`305 / 347` TX diffs; `40 / 42` differing resources; `289 / 295` OO issue diffs)**:
   - In `genomics-3` (263 TX calls, 31 resources) and `mcode-4` (42 TX calls, 9 resources), `http://varnomen.hgvs.org` validation fails in JS with HTTP `500` (`Error validating HGVS code: Non-loopback access disabled`) because JS's `internal:hgvs` provider attempts outbound HTTP blocked by `loopback-only.cjs`, whereas Rust's manifest did not disable live HGVS validation (`200 OK`, `result: true`). This accounts for **100% of remaining diffs in Genomics Reporting and mCODE**.

2. **JS Upstream Duplicate Issues & Coding Version Mutation (`34 / 347` TX diffs; `0` OO diffs)**:
   - `us-core-8` (13 calls): JS repeats identical `VALUESET_VALUE_MISMATCH_CHANGED` issues 2–3× (once per compose include) where Rust emits it cleanly once (`result: false` on both).
   - `us-core-8` (5 calls) & `mcode-4` (15 calls): For unknown RxNorm versions (`05052025`, `06052023`), JS duplicates `UNKNOWN_CODESYSTEM_VERSION` twice in `message` and mutates `codeableConcept.coding[0].version` to `"03022026"` despite failing version resolution (and on 1 obsolete code also appends `INACTIVE_CONCEPT_FOUND` from `03022026`). Both return `result: false` with `0` `OperationOutcome` impact.
   - `mcode-4` (1 call): For unknown `http://hl7.org/fhir/sid/icd-10-cm`, JS repeats `UNKNOWN_CODESYSTEM` 7× vs Rust once (`0` OO impact).

3. **JS `check-codings.js` ConceptMap Target Version Mismatch (`2 / 347` TX diffs; `1` OO diff in `us-core-8`)**:
   - In `Specimen-specimen-example-whole-blood.json` (`v2-0487#WB` + `snomed|http://snomed.info/sct/731000124108#258580003`), Rust **correctly** strips `|version` when querying ConceptMaps (`src/engine/translate.rs:1730`), finds `ConceptMap/102|4.0.1` (`v2-0487#WB -> http://snomed.info/sct` has `equivalence: unmatched`), and emits `warning` `TRANSLATION_WARNING_NOMAP`. JS (`tx/workers/check-codings.js:69`) passes `dest = "http://snomed.info/sct|http://snomed.info/sct/731000124108"` literally to `cm.providesTranslation()`, failing to match `group.target = "http://snomed.info/sct"`.

4. **Display Precedence & Untagged ValueSet Display Language (`6 / 347` TX diffs; `1` OO diff in `ips-2`)**:
   - *BCP-47 ValueSet vs CodeSystem display (`5` TX diffs, `0` OO diffs)*: For `es` (`ValueSet/Languages--0`), `en-GB`, and `en-NZ` (`ValueSet/languages`), Rust returns the ValueSet's enumerated `compose.include.concept.display` (`"Spanish; Castilian"`, `"English (Great Britain)"`, `"English (New Zeland)"` — note the literal typo `"New Zeland"` in HL7 R4's own `ValueSet-languages.json`), whereas JS returns its internal `cs-lang.js` display (`"Spanish"`, `"English (United Kingdom)"`, `"English (New Zealand)"`). Zero `OperationOutcome` impact.
   - *Untagged ValueSet concept display under `displayLanguage: fr-LU` (`1` TX diff, `1` differing resource `Bundle-IPS-examples-Bundle-with-immunization.json`, 5 OO issue diffs)*: `ValueSet-target-diseases-uv-ips` enumerates SNOMED concepts with untagged FSN displays (e.g. `27836007` -> `"Pertussis (disorder)"`). Under `displayLanguage: fr-LU`, Rust sees no `fr-LU` descriptions for SNOMED `27836007` and accepts `"Pertussis"` as a valid default-language SNOMED display (`result: true`, `information: NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`), whereas JS treats the untagged ValueSet FSN `"Pertussis (disorder)"` as matching `fr-LU` while excluding the `en`-tagged SNOMED preferred term `"Pertussis"`, returning `result: false` (`Wrong Display Name 'Pertussis'... Valid display is 'Pertussis (disorder)' (for the language(s) 'fr-LU')`).

---

## Reproducibility & Verification

```bash
python3 -m py_compile tools/ig_dual_run.py
flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock \
  python3 tools/ig_dual_run.py --report /tmp/ig-dual-run.json
```

Rust verification (under `heavy.lock` with `CARGO_TARGET_DIR=~/hobby/.agent-scratch/fhirsmith-next/task259/target-shared`, `RUSTFLAGS="-C debuginfo=0" CARGO_INCREMENTAL=0`):
- `cargo fmt --all --check`: PASS
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test --test ig_dual_run_fixes --locked`: 5 / 5 PASS
- `cargo test --test answers_task133 --test answers_task132 --locked`: 9 / 9 + 5 / 5 PASS
- `cargo test --locked --workspace`: 1,156 passed, 0 failed (195 ignored)
