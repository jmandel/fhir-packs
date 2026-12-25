# Task 268 Stage 1 (Track 1A): Live Full HL7 IG Publisher Dual-Run Report — Wave A (7 New Diverse IGs)

## Executive Summary

We executed **16 full live HL7 IG Publisher (`publisher.jar` v3.0.9) builds** (14 initial dual builds + 2 post-fix live re-verification dual builds) across **7 new diverse real-world HL7 Implementation Guides** (strictly disjoint from the 11 IGs previously built in Tasks 261 & 266: `fhir-ipa`, `fhir-ips`, `davinci-ecdx`, `fhir-mCODE-ig`, `dk-core`, `ch-elm`, `au-fhir-core`, `eu-laboratory`, `fhir-omop-ig`, `eu-mpd-r5`, `eu-base-r5`). Both JS terminology server baselines were exercised end-to-end:

- **Group A — National SNOMED CT / Multilingual R4 IGs (4 IGs, All 34 Editions)**:
  - **Oracle**: PR `#489` `sqlite-v2` JS (`fork/sqlite-v2-format-round2` @ `2d7451db`) with all **34** non-empty `editions-r4dev-final/*.db` editions (Swiss `sct-ch-20260607`/`20230607`, Australian `sct-au-20230731`, Danish, Belgian, Spanish, Swedish, Dutch, UK, US, IPS, LOINC 2.81–2.83, RxNorm, CPT, NDC, ICD-11, OMOP, UNII).
  - **IGs**: `hl7ch/ch-core` (Swiss Core, DE/FR/IT/RM/EN), `hl7au/au-fhir-base` (Australian Base, AU SNOMED `32506021000036107`), `hl7ch/ch-vacd` (Swiss Vaccination, multilingual `ValueSet.compose.include.concept.designation`), `hl7ch/ch-emed` (Swiss eMedication).
- **Group B — UV / US / European ConceptMap & Multi-System IGs (3 IGs, Matched 16 Editions)**:
  - **Oracle**: Classic JS `origin/main` @ `1fd53e86` (post-PR `#494` merge, `snomed.load = "mmap"` over v21 `.cache`, classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-`#489` `rxnorm-v2`).
  - **IGs**: `HL7/sdc` (Structured Data Capture UV), `HL7/fhir-bfdr` (US Birth and Fetal Death Reporting, CPT + SNOMED + LOINC + US Core ValueSets), `hl7-eu/hdr` (HL7 Europe Hospital Discharge Report, IPS + EU Base ValueSets).
  - *(Candidate substitutions: `HL7/davinci-pas` and `hl7-be/core` failed upstream template resolution during `publisher.jar` v3.0.9 startup because `hl7.davinci.template#current` and `hl7.be.fhir.template#current` are absent from the local package cache and the CI build index returned `{}`; they were cleanly substituted with `HL7/sdc`, `HL7/fhir-bfdr`, `hl7ch/ch-emed`, and `hl7-eu/hdr`.)*
- **Candidate**: Rust `fhirsmith-next` — baseline `main` (`88bb7ae`), then rebuilt & live re-verified after fixing **1 genuine Rust parity bug** on branch `task268-pub-wave-a`.

Each Publisher run executed in an isolated copy of the IG repository with a fresh empty `input-cache/txcache`, `-tx http://127.0.0.1:<proxy>/r4`, `-ecosystem n/a`, and `-Dfhir.settings.path=<settings.json>` (`ssrfProtectionEnabled: false`, plus trusted template list), serialized under `heavy.lock` on ports `19740..19769`. Every build verified **0 terminology leaks to `tx.fhir.org`** via `output/qa-txservers.html`.

### Headline Findings

1. **1 genuine Rust parity bug uncovered on live `HL7/fhir-bfdr` build, fixed cleanly in `src/engine/expand/cpt.rs` with an offline deterministic unit/regression test, and live re-verified**:
   - **Bug P3 (`HL7/fhir-bfdr`, US Core `ValueSet/us-core-procedure-code|5.0.1`, 1 `$expand` HTTP `422` vs `200` diff)**: `cpt_walk()` (`src/engine/expand/cpt.rs:165`) hardcoded `ends: vec![]` instead of recording `(members.len(), closed)` after each include clause. In `expand/mod.rs:2885`, `reached` therefore evaluated to `None`, causing `node.deferred` to abort with `422 UNKNOWN_CODESYSTEM_EXP` (`http://www.cms.gov/Medicare/Coding/HCPCSReleaseCodeSets`) even though `include[0]` (CPT, 1,000 codes) + `include[1]` (SNOMED `is-a 71388002`, ~63k codes) had already satisfied `count=1000` and exceeded `limit=10000` before reaching `include[2]` (HCPCS). Populating `ends.push((members.len(), closed))` in `cpt_walk()` restored **HTTP 200 with 1,000 CPT codes and 100.0% byte-for-byte parity** (exact `used-codesystem` `[cpt|2023, sct|...20250901]`, omitting unreached LOINC, exact omitted `total`, exact `valueset-unclosed` extension) on live `fhir-bfdr` re-verification.
2. **100.0% QA Parity Across All 7 New Real-World IGs Post-Fix (`1,487 / 1,487` QA XML files equal, `0` issue diffs, `0` `qa.txt` diffs, `0` active `qa.json` metric deltas)**:
   - **3,624 / 3,624** paired live TX HTTP calls (**0 unmatched**, **0 `tx.fhir.org` leaks**), covering **311 `ValueSet/$expand` calls** (**48,399 expanded codes** across 279 HTTP 200 responses), **16 `$batch-validate-code` calls** (**69 inner validations**), **207 `CodeSystem/$lookup` calls**, **1,049 `ValueSet/$validate-code` calls**, **1,716 `CodeSystem/$validate-code` calls**, **7 `CodeSystem/$subsumes` calls**, **280 `ValueSet GET` reads**, **14 `$cache-control` lifecycle calls** (`x-cache-id`/`x-system-cache-id` on **3,323** requests, `tx-resource` uploads on **15** calls), and **24 metadata calls**.
   - **3 of 7 IGs (`au-fhir-base`, `ch-emed`, `fhir-sdc`) achieved 100.00% byte-for-byte TX parity** (`0` functional diffs across `1,377` functional calls combined).
   - **3,566 / 3,600 (99.06%)** functional TX calls strictly equal post-fix; all **34** remaining functional TX diffs are **0 genuine Rust bugs** (`24` cosmetic SNOMED designation tie-break order, `4` **NEW upstream JS Bug #1** in `worker.js:315,325`, `2` **NEW upstream JS Bug #2** in `validate.js:258-275`, `2` cosmetic `OperationOutcome.issue` ordering swap of identical 3 issues, `1` known Classic `Loinc_2.83f.db` vs `sqlite-v2` `loinc-2.83.db` whole-LOINC order, `1` JS `diagnostics` field on `422 CODESYSTEM_NOT_ENUMERABLE`).
3. **Performance**: Across all 7 IGs (measured via `publisher.jar` internal `Finished @` elapsed time excluding `heavy.lock` queue waits), Rust completed in **1,149.8s** vs JS **1,153.8s** (faster on 5 of 7 IGs: `ch-vacd`, `ch-emed`, `fhir-sdc`, `fhir-bfdr`, `eu-hdr`).
4. **2 Brand-New Upstream JS Bugs Discovered** (exact HTTP reproducers in Section 4):
   - **JS Bug #1 (`tx/workers/worker.js:315,325` in Classic `1fd53e86` and `:316,326` in PR `#489` `2d7451db`)**: Both `listDisplaysFromConcept` and `listDisplaysFromIncludeConcept` iterate `c.designations || []` (plural typo!) instead of FHIR's `c.designation` (singular), silently dropping EVERY `ValueSet.compose.include.concept.designation` during `$validate-code` (whereas `expand.js:319` uses `concept.designation`). In `hl7ch/ch-vacd`, this causes a real false-positive `Wrong Display Name` warning on `http://snomed.info/sct#265940000` (`'Beschäftigt im Veterinärwesen'`, a valid `de-CH` ValueSet designation), inflating `suppressed-warnings` by `+2` (`770` vs Rust `768`).
   - **JS Bug #2 (`tx/workers/validate.js:258-275`, Classic `1fd53e86` & PR `#489` `2d7451db`)**: On a ValueSet with *N* separate versionless `compose.include` clauses for the same system (e.g., `allergy-reaction-uv-ips|2.0.1` in `hl7-eu/hdr`, which has **31** SNOMED includes) and an input coding carrying an unknown edition (`http://snomed.info/sct/11000279109`), JS re-emits `VALUESET_VALUE_MISMATCH_DEFAULT` + `UNKNOWN_CODESYSTEM_VERSION` once per include clause without deduplicating — returning **64 issues (31× repeated pair + 2)** and repeating the 400-byte error message 31× in `message` vs Rust's clean **4 issues**.

---

## 1. Per-IG Dual-Run Summary (Post-Fix Live Verified)

| IG Repository (`commit`) | FHIR | Oracle / Editions | Publisher Time (JS / Rust)\* | `qa.json` (Err / Warn / Hint / Suppr-H / Suppr-W) | QA XML Equal (`Issue Diffs`) | TX Calls (JS / Rust) | Paired Equal / Meta / Func Diff | Unmatched | `tx.fhir.org` Leaks |
|---|---|---|---:|---|---|---:|---:|---:|---|
| **`hl7ch/ch-core`** (`47ef233`) | R4 | PR `#489` `2d7451db` / all-34 | 169.8s / 189.4s | `0 / 68 / 132 / 76 / 29` (delta `0` all) | **141 / 141 (`0`)** | 162 / 162 | **156 / 4 / 2** | `0 / 0` | `0 / 0` |
| **`hl7au/au-fhir-base`** (`0b74957`) | R4 | PR `#489` `2d7451db` / all-34 | 132.9s / 142.3s | `17 / 481 / 198 / 3 / 299` (delta `0` all) | **288 / 288 (`0`)** | 500 / 500 | **496 / 4 / 0** | `0 / 0` | `0 / 0` |
| **`hl7ch/ch-vacd`** (`a2e09d0`) | R4 | PR `#489` `2d7451db` / all-34 | 167.2s / 157.3s | `6 / 89 / 593 / 145 / 768†` (delta `0` active) | **341 / 341 (`0`)** | 455 / 455 | **426 / 4 / 25** | `0 / 0` | `0 / 0` |
| **`hl7ch/ch-emed`** (`b11fe2e`) | R4 | PR `#489` `2d7451db` / all-34 | 122.6s / 114.2s | `0 / 24 / 49 / 27 / 93` (delta `0` all) | **104 / 104 (`0`)** | 141 / 141 | **137 / 4 / 0** | `0 / 0` | `0 / 0` |
| **`HL7/sdc`** (`753df95`) | R4 | Classic `1fd53e86` / matched-16 | 218.2s / 212.4s | `66 / 39 / 530 / 467 / 44` (delta `0` all) | **210 / 210 (`0`)** | 748 / 748 | **744 / 4 / 0** | `0 / 0` | `0 / 0` |
| **`HL7/fhir-bfdr`** (`1f98124`) | R4 | Classic `1fd53e86` / matched-16 | 225.3s / 221.3s | `287 / 333 / 792 / 247 / 142` (delta `0` all) | **329 / 329 (`0`)** | 1,089 / 1,089 | **1,084 / 2 / 3** *(was `1,083/2/4` pre-P3)* | `0 / 0` | `0 / 0` |
| **`hl7-eu/hdr`** (`bcca2a5`) | R4 | Classic `1fd53e86` / matched-16 | 117.8s / 112.9s | `29 / 124 / 27 / 689 / 195` (delta `0` all) | **74 / 74 (`0`)** | 529 / 529 | **523 / 2 / 4** | `0 / 0` | `0 / 0` |
| **Total (7 HL7 IGs)** | 7 R4 | Both Oracles | **1,153.8s / 1,149.8s** | **0 active QA metric deltas** | **1,487 / 1,487 (`0`)** | **3,624 / 3,624** | **3,566 / 24 / 34** *(0 Rust bugs)* | **`0 / 0`** | **`0 / 0`** |

*\*Internal `publisher.jar` build elapsed time from the `Finished @` log footer (excludes `flock heavy.lock` queue wait shared with sibling builds; `fhir-bfdr` timings are from the uncontended post-fix live re-verification run; initial contended `fhir-bfdr` internal times were `275.6s / 272.2s`).*
*†`ch-vacd` had `suppressed-warnings` `768` (Rust) vs `770` (JS) with `0` active `qa.xml` and `0` `qa.txt` diffs — the 2 extra JS suppressed warnings are directly caused by JS Bug #1 (`worker.js:326` `c.designations` typo) falsely flagging `sct#265940000` `'Beschäftigt im Veterinärwesen'` (suppressed by `ch-vacd/input/ignoreWarnings.txt`).*

---

## 2. TX Traffic Breakdown by Operation (Post-Fix)

| Operation | `ch-core` | `au-fhir-base` | `ch-vacd` | `ch-emed` | `fhir-sdc` | `fhir-bfdr` | `eu-hdr` | Total | Post-Fix Functional Diffs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `CodeSystem/$validate-code` | 48 | 169 | 216 | 60 | 402 | 525 | 296 | **1,716** | **0** |
| `ValueSet/$validate-code` | 71 | 129 | 156 | 67 | 123 | 361 | 142 | **1,049** | 8 *(4 JS Bug #1 `worker.js:325`, 2 JS Bug #2 `validate.js:258`, 2 issue-order swap)* |
| `ValueSet/$expand` | 31 | 26 | 59 | 8 | 78 | 91 | 18 | **311** | 23 *(21 SNOMED-CH desig tie-break order, 1 Classic-vs-v2 LOINC order, 1 JS `diagnostics` on `422`)* |
| `ValueSet GET` | 3 | 135 | 3 | 0 | 130 | 1 | 8 | **280** | **0** |
| `CodeSystem/$lookup` | 3 | 34 | 14 | 0 | 4 | 96 | 56 | **207** | 3 *(3 SNOMED desig tie-break order — identical multisets)* |
| `$batch-validate-code` | 0 | 0 | 1 *(11)* | 0 | 4 *(6)* | 11 *(52)* | 0 | **16** *(69 inner)* | **0** |
| `$cache-control` | 2 | 2 | 2 | 2 | 2 | 2 | 2 | **14** | **0** |
| `CodeSystem/$subsumes` | 0 | 1 | 0 | 0 | 1 | 0 | 5 | **7** | **0** |
| `GET /r4/metadata` | 2 | 2 | 2 | 2 | 2 | 1 | 1 | **12** | *(metadata-only)* |
| `GET /r4/metadata?mode=terminology` | 2 | 2 | 2 | 2 | 2 | 1 | 1 | **12** | *(metadata-only)* |
| **Total** | **162** | **500** | **455** | **141** | **748** | **1,089** | **529** | **3,624** | **34** *(0 Rust bugs)* |

Additional protocol metrics verified end-to-end across all 7 IGs (post-fix):
- **Expanded codes**: **48,399** total codes across **279** HTTP 200 `$expand` responses (`ch-core`: 8,185 / 30; `au-fhir-base`: 3,933 / 14; `ch-vacd`: 8,496 / 59; `ch-emed`: 2,872 / 8; `fhir-sdc`: 2,831 / 78; `fhir-bfdr`: 10,202 / 74 post-fix [was 9,202 / 73 pre-P3]; `eu-hdr`: 11,880 / 16).
- **TX session cache & uploads**: `POST /r4/$cache-control?mode=start` / `mode=finish` paired 100% (`14/14`); `x-cache-id`/`x-system-cache-id` carried on **3,323** requests; `tx-resource` uploaded on **15** requests (`ch-core`: 3, `au-fhir-base`: 1, `ch-vacd`: 4, `ch-emed`: 1, `fhir-bfdr`: 6).
- **QA text parity**: `qa.txt` showed **0 differing sections and 0 differing lines** across all 7 IGs.

---

## 3. Genuine Rust Parity Bug Uncovered, Fixed & Live Re-Verified

### Bug P3 — `cpt_walk()` Omitted Per-Include `ends`, Causing Paged Expansion to Abort on Unreached Deferred Unknown CodeSystems (`HL7/fhir-bfdr`)

- **Impact**: `1` `ValueSet/$expand` TX diff (HTTP `422` vs `200`, `1,000` expanded codes missing) on `http://hl7.org/fhir/us/core/ValueSet/us-core-procedure-code|5.0.1` with `count=1000, offset=0, _limit=10000, excludeNested=true`.
- **Root Cause**: `us-core-procedure-code|5.0.1` has 6 `compose.include` clauses:
  1. `include[0]`: `http://www.ama-assn.org/go/cpt` (AMA-capped `maxCodes = 1000` edition)
  2. `include[1]`: `http://snomed.info/sct` (`filter: concept is-a 71388002`, ~63k codes)
  3. `include[2..4]`: `HCPCSReleaseCodeSets`, `ICD10`, `CDT` (uninstalled -> recorded in `node.deferred` at position `2`)
  4. `include[5]`: `http://loinc.org`
  - Because `involves_cpt(&node)` is true, `select_page` (`src/engine/expand/mod.rs:2745`) dispatches to `cpt_walk()` (`src/engine/expand/cpt.rs`).
  - Unlike `keys_tracking()` (`expand/mod.rs:307`) and `direct()` (`expand/mod.rs:1817`), `cpt_walk()` hardcoded `ends: vec![]` at `src/engine/expand/cpt.rs:165`.
  - Consequently, `reached` in `expand/mod.rs:2885` evaluated to `None`, so line `2903` (`node.deferred.iter().find(|(position, _)| reached.is_none_or(|r| *position < r))`) always fired on the deferred `HCPCSReleaseCodeSets` include at position `2`, returning `422 UNKNOWN_CODESYSTEM_EXP` even though `include[0]` (CPT, 1,000) + `include[1]` (SNOMED, ~63k) already satisfied `count=1000` and exceeded `stop = (offset + count).max(limit) = 10,000`.
- **Fix (`src/engine/expand/cpt.rs`)**: Track `let mut ends = Vec::new();` in `cpt_walk()`, push `(members.len(), closed)` after each include clause (including the `count_only` fast path), and pass `ends` into `Selection`. Downstream `expand/mod.rs` then computes `reached = Some(2)`, suppresses deferred unknown-system errors at position `>= 2`, computes `page.closed` from `ends[1]`, omits `total`, and emits `used-codesystem` strictly for `include[0]` (CPT) and `include[1]` (SNOMED).
- **Regression Test**: `engine::expand::cpt::tests::cpt_walk_records_ends_so_paged_expand_stops_before_deferred_unknown_system` in `src/engine/expand/cpt.rs` (synthesizes an offline `tx-terminology/1` SQLite edition with `expansionLimits = {"maxCodes": 3}` plus a 10-code second CodeSystem, an unknown third CodeSystem, and a trailing fourth CodeSystem; asserts `200` + omitted `total` + exact `used-codesystem` excluding trailing system when `include[0]+include[1] >= limit`, and `422 UNKNOWN_CODESYSTEM_EXP` when `limit` is larger or unpaged).
- **Live Re-Verification (`HL7/fhir-bfdr`)**: `us-core-procedure-code|5.0.1` `$expand` shifted from `422` → **HTTP `200` byte-for-byte identical to Classic JS** (`1,000` CPT codes, exact `used-codesystem` `[cpt|2023, sct|...20250901]`, exact `valueset-unclosed` extension); `fhir-bfdr` `$expand` diffs dropped `1` → **`0 / 91`**, TX paired equal `1,083` → **`1,084`**, QA XML **`329 / 329 (0 diffs)`**.

---

## 4. Detailed Triage of All 34 Remaining Post-Fix Functional TX Diffs (0 Rust Bugs)

| Category | IG(s) | TX Diffs | QA Diffs | Classification | Root Cause & Exact Evidence |
|---|---|---:|---:|---|---|
| **1. SNOMED Designation Tie-Break Order** | `ch-vacd` (`21` `$expand`, `1` `$lookup`), `fhir-bfdr` (`1` `$lookup`), `eu-hdr` (`1` `$lookup`) | 24 | 0 | **Cosmetic Tie-Break Order (Not a Rust Bug)** | Exact same `display` and exact same designation multisets (`sort_keys=True` verified 100% identical across all 21 `$expand` calls and all 3 `$lookup` calls: `13/13` on `ch-vacd`, `9/9` on `fhir-bfdr`, `8/8` on `eu-hdr`). Intentional RF2 `item.id` tie-break order (`tests/answers_task243_editions.rs`). |
| **2. `c.designations` Typo Dropping ValueSet Designations** | `ch-core` (`1` `$validate-code`), `ch-vacd` (`3` `$validate-code`) | 4 | 0 *(+2 JS suppressed warnings)* | **NEW Upstream JS Bug #1 (`1fd53e86` & PR `#489` `2d7451db`)** | `tx/workers/worker.js:315,325` (`1fd53e86`; `:316,326` in `2d7451db`) iterates `c.designations || []` (plural) instead of FHIR's `c.designation` (singular), so `$validate-code` drops every `ValueSet.compose.include.concept.designation`. On `ch-vacd`, JS falsely warns `Wrong Display Name` on valid `de-CH` designation `'Beschäftigt im Veterinärwesen'` (`sct#265940000`); on `ch-core` (`371535009`) & `ch-vacd` (`41000179103`), JS omits the ValueSet's `de-CH`/`fr-CH` choices. Reproducer below. |
| **3. 31× Duplicate Unknown-Version Issues Across Multi-Include VS** | `eu-hdr` (`2` `$validate-code`) | 2 | 0 | **NEW Upstream JS Bug #2 (`1fd53e86` & PR `#489` `2d7451db`)** | On `allergy-reaction-uv-ips\|2.0.1` (31 separate versionless SNOMED `compose.include` clauses) with unknown Czech SNOMED edition `http://snomed.info/sct/11000279109` (`81950002`, `418363000`), `tx/workers/validate.js:258-275` runs once per include clause without deduplicating, emitting **64 issues** (31× `VALUESET_VALUE_MISMATCH_DEFAULT` + 31× `UNKNOWN_CODESYSTEM_VERSION` + 2) and repeating the error string 31× in `message`, vs Rust's clean **4 issues**. Reproducer below. |
| **4. `OperationOutcome.issue` Order Swap (Identical 3 Issues)** | `fhir-bfdr` (`2` `$validate-code`) | 2 | 0 | **Cosmetic Issue Order (Identical Issue Set)** | On `us-core-procedure-code\|5.0.1` validating draft `CodeSystem-local-bfdr-codes\|2.0.0` (`assistedventfollowingdelivery`, `assistedventmorethan6hrs`), both servers return identical `result: false` and the exact same 3 issues (`MSG_DRAFT_SRC_STATUS`, `None_of_the_provided_codes_are_in_the_value_set_one`, `TX_GENERAL_CC_ERROR_MESSAGE`); Rust emits `MSG_DRAFT_SRC_STATUS` first, JS second. |
| **5. Classic vs `sqlite-v2` Whole-LOINC Paged Order** | `eu-hdr` (`1` `$expand`) | 1 | 0 | **Known Classic `.db` vs `sqlite-v2` Format Order** | On `medicalTestResult-eu\|2.0.1` (whole `http://loinc.org` + NPU, `count=1000`), Rust (`loinc-2.83.db` `tx-terminology/1`, matching PR `#489`) starts with LOINC Parts (`LP100001-9`…), whereas Classic JS (`Loinc_2.83f.db`) starts with numeric codes (`100000-9`…). Both return 1,000 codes cleanly. |
| **6. JS `diagnostics` Trace Field on 422 `OperationOutcome`** | `ch-core` (`1` `$expand`) | 1 | 0 | **Cosmetic JS `diagnostics` Trace Field** | On `422 CODESYSTEM_NOT_ENUMERABLE` (`urn:ietf:bcp:13`), both servers return identical status `422`, severity, code, `details.text`, `tx-issue-type`, and `operationoutcome-message-id`; JS additionally populates `issue[0].diagnostics` (`"0ms tx-op\n1ms start working..."`). |

### New Upstream JS Bug #1 Reproducer (`tx/workers/worker.js:315,325` — `c.designations` Typo Drops `ValueSet.compose.include.concept.designation` in `$validate-code`)

Affects both Classic JS `origin/main` (`1fd53e86`, lines `315,325`) and PR `#489` (`2d7451db`, lines `316,326`):

```bash
curl -sS -X POST "http://127.0.0.1:<port>/r4/ValueSet/\$validate-code" \
  -H "Content-Type: application/fhir+json" \
  -d '{
    "resourceType": "Parameters",
    "parameter": [
      {
        "name": "valueSet",
        "resource": {
          "resourceType": "ValueSet",
          "url": "http://example.org/ValueSet/ch-vacd-desig-repro",
          "status": "active",
          "compose": {
            "include": [{
              "system": "http://snomed.info/sct",
              "concept": [{
                "code": "265940000",
                "display": "Animal health occupation (occupation)",
                "designation": [{
                  "language": "de-CH",
                  "value": "Beschäftigt im Veterinärwesen"
                }]
              }]
            }]
          }
        }
      },
      {
        "name": "coding",
        "valueCoding": {
          "system": "http://snomed.info/sct",
          "code": "265940000",
          "display": "Beschäftigt im Veterinärwesen"
        }
      },
      {"name": "displayLanguage", "valueString": "de-CH"},
      {"name": "lenient-display-validation", "valueBoolean": true}
    ]
  }'
```

- **Expected / Rust**: `result: true`, **0 issues**, no `Wrong Display Name` warning (`'Beschäftigt im Veterinärwesen'` is an explicit `de-CH` designation on `ValueSet.compose.include.concept.designation`).
- **Actual JS (`1fd53e86` & `2d7451db`)**: Emits false-positive warning `"Wrong Display Name 'Beschäftigt im Veterinärwesen' for http://snomed.info/sct#265940000. Valid display is 'Animal health occupation (occupation)' (for the language(s) 'de-CH')"` because `worker.js:325` reads `c.designations` instead of `c.designation` (unlike `expand.js:319`, which correctly reads `concept.designation`).

### New Upstream JS Bug #2 Reproducer (`tx/workers/validate.js:258-275` — N× Duplicate `VALUESET_VALUE_MISMATCH_DEFAULT` + `UNKNOWN_CODESYSTEM_VERSION` on Multi-Include ValueSets)

Affects both Classic JS `origin/main` (`1fd53e86`) and PR `#489` (`2d7451db`):

```bash
curl -sS -X POST "http://127.0.0.1:<port>/r4/ValueSet/\$validate-code" \
  -H "Content-Type: application/fhir+json" \
  -d '{
    "resourceType": "Parameters",
    "parameter": [
      {
        "name": "valueSet",
        "resource": {
          "resourceType": "ValueSet",
          "url": "http://example.org/ValueSet/multi-include-sct",
          "status": "active",
          "compose": {
            "include": [
              {"system": "http://snomed.info/sct", "concept": [{"code": "418363000"}]},
              {"system": "http://snomed.info/sct", "concept": [{"code": "271807003"}]},
              {"system": "http://snomed.info/sct", "concept": [{"code": "247472004"}]}
            ]
          }
        }
      },
      {
        "name": "codeableConcept",
        "valueCodeableConcept": {
          "coding": [{
            "system": "http://snomed.info/sct",
            "version": "http://snomed.info/sct/11000279109",
            "code": "81950002"
          }]
        }
      },
      {"name": "default-to-latest-version", "valueBoolean": true}
    ]
  }'
```

- **Expected / Rust**: **4 issues** (1× `VALUESET_VALUE_MISMATCH_DEFAULT`, 1× `UNKNOWN_CODESYSTEM_VERSION`, 1× `None_of_the_provided_codes_are_in_the_value_set_one`, 1× `TX_GENERAL_CC_ERROR_MESSAGE`), concise `message`.
- **Actual JS (`1fd53e86` & `2d7451db`)**: **8 issues** (3× duplicate `VALUESET_VALUE_MISMATCH_DEFAULT` + 3× duplicate `UNKNOWN_CODESYSTEM_VERSION` + 2) — scaling linearly to **64 issues** on `allergy-reaction-uv-ips|2.0.1` (31 SNOMED includes) in `hl7-eu/hdr`.

---

## 5. Verification & Cleanup

Files changed on branch `task268-pub-wave-a` (strictly within exclusive ownership, zero overlap with `task268-big-fuzz`):
- `src/engine/expand/cpt.rs` (Bug P3 fix + offline deterministic regression test)
- `docs/review/t268-publisher-wave-a.md` (this report)

Quality gates verified under `flock -o /home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task268/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings)
- `cargo test --locked -p fhirsmith-next --lib`: PASS (**503 passed, 0 failed**, incl. `cpt_walk_records_ends_so_paged_expand_stops_before_deferred_unknown_system`)
- `cargo test --locked -p fhirsmith-next --test core --test regressions --test fuzz_regressions`: PASS

Cleanup verified:
- Deleted ALL cloned IG repos (`task268/pub-a-repos/`), publisher build/work/result dirs (`task268/pub-a-work/`), temp binaries (`task268/server-t268-pub-a`, `task268/server-t268-pub-a-fixed`, `task268/pub-a-build.log`), and temp detached JS worktrees (`task268/js-classic-pub-a`, `task268/js-v2-pub-a` + `git -C .../task204/js worktree prune`).
- Verified `0` listeners on ports `19740..19769`.
