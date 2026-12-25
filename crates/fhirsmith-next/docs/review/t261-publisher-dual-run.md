# Task 261 Track 2: Full Live HL7 IG Publisher (`publisher.jar`) End-to-End Dual-Run Report

## Executive Summary

We built a reproducible end-to-end HL7 IG Publisher dual-run harness ([`tools/publisher_dual_run.py`](../../tools/publisher_dual_run.py)) and executed **8 full live HL7 IG Publisher (`publisher.jar` v3.0.9) builds** across **4 diverse real-world HL7 FHIR R4 Implementation Guides** (`HL7/fhir-ipa`, `HL7/fhir-ips`, `HL7/davinci-ecdx`, `HL7/fhir-mCODE-ig`) against two terminology servers aligned on the exact same **16 terminology editions** (`classic-oracle-setup.md`, HGVS disabled uniformly offline):

- **Oracle**: Classic JS `origin/main` (`604b9c39`, `snomed.load = "mmap"` over v21 `.cache`, classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-#489 `rxnorm-v2`, `internal:hgvs` omitted).
- **Candidate**: Rust `fhirsmith-next` (`server-t260b` @ `fce0eaa`, `editions-r4dev-final/*.db`, `hgvs_validation_url: null`, `fhirsmith_expansion_order: true`).

Each Publisher build ran in an isolated copy of the IG repository with a fresh empty `input-cache/txcache`, `-tx http://127.0.0.1:<proxy>/r4`, `-ecosystem n/a`, and `-Dfhir.settings.path=<settings.json>` (`ssrfProtectionEnabled: false`), serialized under `heavy.lock`. All builds verified **0 terminology leaks to `tx.fhir.org`** via `output/qa-txservers.html`.

### Headline Findings

1. **Zero genuine Rust bugs** across **4 complete HL7 IG Publisher builds** (**604 QA files**, **3,681 Rust / 3,684 Classic live TX HTTP calls**, **456 `ValueSet/$expand` calls expanding 59,934 codes**, **41 `$batch-validate-code` calls covering 2,099 inner validations**, **198 `CodeSystem/$lookup` calls**, **555 `ValueSet/$validate-code` calls**, **2,393/2,396 `CodeSystem/$validate-code` calls**, **5 `CodeSystem/$subsumes` calls**, **11 `ValueSet GET` reads**, and **8 `$cache-control` TX session lifecycle calls** with `x-cache-id` headers on **3,658** requests).
2. **100.0% QA Parity on 3 of 4 IGs (`fhir-ipa`, `fhir-ips`, `davinci-ecdx`)**:
   - **0 differing QA files out of 253** (`34 + 119 + 100`), **0 `qa.json` count deltas** (`errs`, `warnings`, `hints`, `broken-links`, `suppressed-hints`, `suppressed-warnings`), **0 `qa.xml` issue diffs**, and **0 `qa.txt` line diffs**.
   - **989 / 990 (99.90%)** paired functional TX calls byte-for-byte semantically identical across those 3 IGs (`fhir-ipa`: `81/81`, `davinci-ecdx`: `114/114`, `fhir-ips`: `794/795`).
   - The lone TX diff across those 3 IGs is a single cosmetic `CodeSystem/$lookup` `rank == 2` designation-order swap on SNOMED `52734007` (`"Total replacement of hip"`) in `HL7/fhir-ips` (identical 8/8 designation set; Rust intentionally orders same-rank rows by `(fine_rank, item.id)` per `tests/answers_task243_editions.rs` to preserve cache-imported multilingual edition order such as `sct-es-20250510`, while RF2-built `sct-intl-20260701.db` inserts `sct2_Description` before `sct2_TextDefinition`).
3. **`HL7/fhir-mCODE-ig` (108 ValueSets, 55 Profiles, 209 Instances, ConceptMap `TG263CM`, 2,679/2,682 TX calls) — 0 genuine Rust bugs**:
   - **2,592 / 2,677 (96.82%)** paired functional TX calls identical — including **336/336 non-HGVS `ValueSet/$expand` calls (100%)**, **30/30 `$batch-validate-code` calls (1,885 inner validations, 100%)**, **123/123 `CodeSystem/$lookup` calls (100%)**, and **1/1 `ValueSet GET` (100%)**.
   - Every one of the **85 paired functional TX diffs**, **3 Classic-only HGVS retries**, and **21 differing QA files (`103` issue diffs across `351` QA files)** is 100% explained by two non-Rust-bug causes already established in Task 260:
     - **Disabled HGVS (`45` TX diffs + `3` Classic-only retries; `73` QA issue diffs)**: Rust with `hgvs_validation_url: null` returns HTTP `503` (`"HGVS reference validation is unavailable: no validation endpoint configured"`) on `http://varnomen.hgvs.org` validation and HTTP `422` (`not-supported`) on `$expand`, whereas Classic JS with `internal:hgvs` omitted treats HGVS as an unknown CodeSystem (HTTP `200` `UNKNOWN_CODESYSTEM` / HTTP `422` `not-found`).
     - **Upstream Classic JS bugs (`40` TX diffs; `30` QA issue diffs)**:
       - `17` SNOMED `20240201` unknown-version calls (`validate.js:1265` `noVParams=false` bug causes Classic JS to emit `UNKNOWN_CODESYSTEM` instead of `UNKNOWN_CODESYSTEM_VERSION`; drives all `30` non-HGVS QA issue diffs).
       - `15` RxNorm `06052023` unknown-version calls (Classic JS repeats the `UNKNOWN_CODESYSTEM_VERSION` message twice and spuriously mutates `codeableConcept.coding[0].version = "03022026"` on a failed validation; `0` QA diffs).
       - `7` grouping ValueSet `mcode-primary-cancer-disorder-vs` calls (Classic JS repeats the same `UNKNOWN_CODESYSTEM_VERSION` string 6× in `message` while emitting only 2 deduplicated `issues`; `0` QA diffs).
       - `1` grouping ValueSet `mcode-cancer-disorder-vs` call (`icd-10-cm#C50.811`: Classic JS repeats `UNKNOWN_CODESYSTEM` 7× in both `message` and `issues`, producing 9 issues vs Rust's 3 deduplicated issues; `0` QA diffs).

---

## Aligned Dual-Run Environment

- **IG Publisher**: `org.hl7.fhir.publisher.core` **v3.0.9** (`publisher.jar`), Java 17 (`-Xmx4g -Xss8m`), SUSHI v3.21.1, Jekyll 4.4.1.
- **Ports**: Isolated within `19630..19659` (`Rust :19630`, `Classic JS :19631`, `Rust Proxy :19632`, `Classic Proxy :19633`).
- **16 Aligned Terminology Editions** (exact 1-to-1 match across both servers):
  - SNOMED CT (6): Intl `20260701` (`!`), Intl `20250201`, US `20250901`, NL `20260930`, UK `20261021`, Test `20250909`
  - LOINC (2): `2.83` (`!`), `2.82`
  - RxNorm (1): `03022026` (`!`)
  - CPT `2023`, NDC `20261117`, ICD-11 `2026-01` (MMS + ICF + Foundation/Entity), OMOP `20240716`, UNII `2024-06-22`
- **Packages & File Resources**: `hl7.fhir.r4.core#4.0.1` + `hl7.terminology#7.5.0=tho` + `config/replay.t1.local.json` file resources; UCUM + built-ins (`lang`, `country`, `currency`, `areacode`, `mimetypes`, `usstates`, `urls`); HGVS disabled offline (`internal:hgvs` omitted in Classic JS; `hgvs_validation_url: null` in Rust).

---

## Per-IG Dual-Run Summary

| IG Repository (`commit`) | Build Time (Classic / Rust) | `qa.json` (Err / Warn / Hint / Suppr-H / Suppr-W) | QA XML Files Equal (`Issue Diffs`) | TX Calls (Classic / Rust) | TX Paired Equal / Meta / Func Diff | Unmatched (R / C) | `tx.fhir.org` Leaks |
|---|---:|---|---|---:|---:|---:|---|
| **`HL7/fhir-ipa`** (`f05721d`) | 56.5s / 47.1s | **5 / 15 / 216 / 2 / 1** (delta `0` all) | **34 / 34 (`0`)** | 83 / 83 | **81 / 2 / 0** | `0 / 0` | `0 / 0` |
| **`HL7/fhir-ips`** (`df27097`) | 162.8s / 210.4s | **43 / 49 / 74 / 5718 / 62** (delta `0` all) | **119 / 119 (`0`)** | 797 / 797 | **794 / 2 / 1**\* | `0 / 0` | `0 / 0` |
| **`HL7/davinci-ecdx`** (`181c642`) | 113.6s / 123.7s | **51 / 37 / 15 / 1178 / 161** (delta `0` all) | **100 / 100 (`0`)** | 122 / 122 | **114 / 8 / 0** | `0 / 0` | `0 / 0` |
| **`HL7/fhir-mCODE-ig`** (`543477b`) | 167.8s / 274.9s | C: `1376 / 701 / 230 / 42 / 109`<br>R: `1410 / 672 / 252 / 43 / 109`† | 330 / 351 (`103`)† | 2,682 / 2,679 | **2,592 / 2 / 85**† | `0 / 3`† | `0 / 0` |
| **Total (4 HL7 R4 IGs)** | **500.6s / 656.0s** | **0 Rust-bug QA deltas** | **583 / 604 (`103` non-Rust-bug)** | **3,684 / 3,681** | **3,581 / 14 / 86** | **`0 / 3`** | **`0 / 0`** |

*\* `fhir-ips`: single cosmetic SNOMED `$lookup` `rank == 2` designation-order diff (`52734007`, 8/8 identical designations; RF2 `item.id` vs `.cache`).*
*† `fhir-mCODE-ig`: all 21 differing QA files (`103` issue diffs), 85 functional TX diffs, and 3 Classic-only retries stem exclusively from disabled-HGVS HTTP 503 vs 200 (`45+3` TX, `73` QA issues) and upstream Classic JS bugs (`40` TX, `30` QA issues).*

---

## TX Traffic Breakdown by Operation

| Operation | `fhir-ipa` | `fhir-ips` | `davinci-ecdx` | `fhir-mCODE-ig` (R / C) | Total (R / C) | Functional Diffs |
|---|---:|---:|---:|---:|---:|---:|
| `CodeSystem/$validate-code` | 45 | 402 | 30 | 1,916 / 1,919 | **2,393 / 2,396** | 29 *(28 HGVS 503, 1 JS `noVParams=false`)* |
| `ValueSet/$validate-code` | 16 | 217 | 54 | 268 / 268 | **555 / 555** | 55 *(16 HGVS 503, 39 upstream JS bugs)* |
| `ValueSet/$expand` | 1 | 101 | 17 | 337 / 337 | **456 / 456** | 1 *(1 HGVS `422 not-supported` vs `not-found`)* |
| `CodeSystem/$lookup` | 17 | 53 | 5 | 123 / 123 | **198 / 198** | 1 *(1 cosmetic SNOMED `52734007` order)* |
| `$batch-validate-code` | 0 | 10 *(102 inner)* | 1 *(112 inner)* | 30 *(1,885 inner)* | **41** *(2,099 inner)* | **0** |
| `ValueSet GET` | 0 | 5 | 5 | 1 / 1 | **11 / 11** | **0** |
| `POST /r4/$cache-control` | 2 | 2 | 2 | 2 / 2 | **8 / 8** | **0** |
| `CodeSystem/$subsumes` | 0 | 5 | 0 | 0 / 0 | **5 / 5** | **0** |
| `GET /r4/metadata` | 1 | 1 | 4 | 1 / 1 | **7 / 7** | *(metadata-only)* |
| `GET /r4/metadata?mode=terminology` | 1 | 1 | 4 | 1 / 1 | **7 / 7** | *(metadata-only)* |
| **Total** | **83** | **797** | **122** | **2,679 / 2,682** | **3,681 / 3,684** | **86** *(0 Rust bugs)* |

Additional protocol coverage verified end-to-end:
- **Expanded codes verified**: `59,934` total codes across `140` HTTP 200 `$expand` responses (`fhir-ipa`: 1,000; `fhir-ips`: 47,425 across 99 expansions; `davinci-ecdx`: 3,491 across 11 expansions; `fhir-mCODE-ig`: 8,018 across 29 expansions + 308 matched HTTP 422 expansions on pinned uninstalled SNOMED `20240201`) — **0 diffs on all 455 non-HGVS `$expand` calls**.
- **TX session tracking**: `POST /r4/$cache-control?mode=start` / `mode=finish` paired 100% on all 4 IGs; `x-cache-id` carried on `3,658` requests (`80 + 789 + 114 + 2,675`); `tx-resource` uploaded on `16` calls (`1 + 4 + 11`).
- **QA parity**: `qa.txt` diff counts matched `qa.xml` exactly across all 4 IGs (`0/0`, `0/0`, `0/0`, `21 sections / 103 lines`).

---

## Detailed Triage of All 86 Functional TX Diffs & 103 QA Issue Diffs

| Category | IG(s) | TX Diffs (+ Unmatched) | QA Issue Diffs | Classification | Root Cause & Exact Evidence |
|---|---|---:|---:|---|---|
| **1. Disabled HGVS HTTP `503` vs `200`** | `fhir-mCODE-ig` | 45 (+3 Classic retries) | 73 *(51 direct + 22 cascading profile-slice hints)* | **Offline Config Asymmetry (Not a Rust Bug)** | Classic JS omits `internal:hgvs` -> HTTP `200` `UNKNOWN_CODESYSTEM` on `$validate-code` (`28` CS + `16` VS) and HTTP `422` `not-found` on `$expand` (`1`). Rust with `"hgvs_validation_url": null` still recognizes `http://varnomen.hgvs.org` as an unconfigured built-in -> HTTP `503` (`transient`, `"HGVS reference validation is unavailable: no validation endpoint configured"`) on `$validate-code` and HTTP `422` `not-supported` on `$expand`. Because HTTP `503` causes IG Publisher to emit an error rather than `UNKNOWN_CODESYSTEM` warning on `Observation-genomic-variant-*`, `DiagnosticReport-gx-genomics-report-*` also emits 22 cascading `Details_for__matching_against_Profile_` slice hints. |
| **2. Unknown SNOMED `20240201` (`noVParams=false`)** | `fhir-mCODE-ig` | 17 *(15 VS + 1 CS + 1 multi-coding VS)* | 30 *(29 `UNKNOWN_CODESYSTEM_VERSION` vs `UNKNOWN_CODESYSTEM` + 1 `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED`)* | **Upstream Classic JS Bug (Rust Spec-Correct)** | `fhir-mCODE-ig` pins `system-version=http://snomed.info/sct\|http://snomed.info/sct/900000000000207008/version/20240201` (uninstalled in the matched 16-edition set). Classic JS `tx/workers/validate.js:1265` calls `findCodeSystem(..., noVParams=false)`, re-applying the pinned version and erroneously emitting `UNKNOWN_CODESYSTEM` (`http://snomed.info/sct`) instead of `UNKNOWN_CODESYSTEM_VERSION` listing installed editions. Rust accurately reports `UNKNOWN_CODESYSTEM_VERSION` (matching `t260-qas-3way-sweep.md` §3). |
| **3. Unknown RxNorm `06052023` Duplicate Message & Version Mutation** | `fhir-mCODE-ig` | 15 *(VS `$validate-code`)* | 0 | **Upstream Classic JS Bug (Rust Spec-Correct)** | On `http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.4` (grouping ValueSet importing 2 RxNorm `06052023` ValueSets), Classic JS concatenates the identical `UNKNOWN_CODESYSTEM_VERSION` message twice in `message` and spuriously mutates `codeableConcept.coding[0].version = "03022026"` despite `result: false`. Rust emits the message once and leaves `coding.version` untouched. |
| **4. Grouping ValueSet Repeated Messages/Issues** | `fhir-mCODE-ig` | 8 *(7 `mcode-primary-cancer-disorder-vs` + 1 `mcode-cancer-disorder-vs`)* | 0 | **Upstream Classic JS Bug (Rust Spec-Correct)** | On `mcode-primary-cancer-disorder-vs` (imports 6 child ValueSets), Classic JS repeats the same `UNKNOWN_CODESYSTEM_VERSION` string 6× in `message` while keeping only 2 `issues`. On `mcode-cancer-disorder-vs` (`icd-10-cm#C50.811`), Classic JS repeats `UNKNOWN_CODESYSTEM` 7× in both `message` and `issues` (9 issues vs Rust's 3 deduplicated issues). |
| **5. SNOMED `$lookup` `rank == 2` Designation Order** | `fhir-ips` | 1 *(`CodeSystem/$lookup` `#52734007`)* | 0 | **Cosmetic Importer Row Order (Intentional in Rust)** | On SNOMED `52734007` (*"Total replacement of hip"*), both servers return the exact same 8 designations (`1` preferred synonym + `7` `rank == 2` designations). Classic `.cache` lists `Definition` (`external_id=3518031017`) before `Synonym` `"Insertion of hip prosthesis, total"` (`external_id=3518032012`), whereas RF2-built `sct-intl-20260701.db` inserts `sct2_Description` (`item.id=696354`) before `sct2_TextDefinition` (`item.id=696355`). Rust intentionally orders same-rank rows by `(fine_rank, item.id)` (guarded by `tests/answers_task243_editions.rs::snomed_lookup_designations_order_by_item_id_not_external_id`) so cache-imported multilingual editions like `sct-es-20250510` preserve `.cache` language order. |

*Note on `davinci-ecdx` initial run*: An initial run encountered a transient external `hl7.org` HTTP `503 Service Unavailable` during the Publisher's US Core cross-version comparison on the Rust pass (`-2` suppressed warnings, `-6` metadata calls). Re-running once `hl7.fhir.us.core#10.0.0-ballot` was cached locally produced **122/122 calls**, **114/114 functional TX equal**, **8 metadata-only**, **0 QA diffs**, and **0 suppressed-warning delta**.

---

## Reproducibility & Verification Commands

```bash
python3 -m py_compile tools/publisher_dual_run.py

python3 tools/publisher_dual_run.py \
  --ig fhir-ipa=/path/to/fhir-ipa \
  --ig fhir-ips=/path/to/fhir-ips \
  --ig davinci-ecdx=/path/to/davinci-ecdx \
  --ig fhir-mCODE-ig=/path/to/fhir-mCODE-ig
```

Rust workspace quality gates verified under `flock /home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task261/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `python3 -m py_compile tools/publisher_dual_run.py`: PASS
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS
- `cargo test --locked --lib`: PASS
