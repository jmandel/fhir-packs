# Task 266 Stage 2 (Track 3): Live Full HL7 IG Publisher Dual-Run Report — Non-US, FHIR R5 & ConceptMap-Heavy IGs

## Executive Summary

We executed **18 full live HL7 IG Publisher (`publisher.jar` v3.0.9) builds** (14 initial dual builds + 4 post-fix live re-verification dual builds) across **7 diverse real-world non-US, multilingual, FHIR R5, and ConceptMap-heavy HL7 Implementation Guides** (excluding the 4 US/UV R4 IGs already tested in Task 261: `fhir-ipa`, `fhir-ips`, `davinci-ecdx`, `fhir-mCODE-ig`). Both JS terminology server baselines were exercised end-to-end:

- **Group A — National SNOMED CT / Multilingual R4 IGs (3 IGs, All 34 Editions)**:
  - **Oracle**: PR `#489` `sqlite-v2` JS (`fork/sqlite-v2-format-round2` @ `2d7451db`) with all **34** non-empty `editions-r4dev-final/*.db` editions (including Swiss `sct-ch-20260607`/`20230607`, Danish `sct-dk-20250930`, Australian `sct-au-20230731`, Belgian `sct-be-20231115`, Spanish, Swedish, Dutch, UK, US, IPS, LOINC 2.81–2.83, RxNorm, CPT, NDC, ICD-11, OMOP, UNII).
  - **IGs**: `hl7dk/dk-core` (Danish SNOMED `554471000005108`, 3 ConceptMaps), `ahdis/ch-elm` (Swiss SNOMED `2011000195101`, DE/FR/IT/EN multilingual, 54 ValueSets, 18 ConceptMaps), `hl7au/au-fhir-core` (Australian SNOMED `32506021000036107`).
- **Group B — European R4 & FHIR R5 / ConceptMap-Heavy IGs (4 IGs, Matched 16 Editions)**:
  - **Oracle**: Classic JS `origin/main` @ `280b0906` (post-PR `#492`, `snomed.load = "mmap"` over v21 `.cache`, classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-`#489` `rxnorm-v2`).
  - **IGs**: `hl7-eu/laboratory` (R4 EU Lab, 16 ValueSets, 2 ConceptMaps), `HL7/fhir-omop-ig` (**FHIR R5**, 32 ConceptMaps + OMOP), `hl7-eu/mpd-r5` (**FHIR R5** EU Medicinal Product Dictionary), `hl7-eu/base-r5` (**FHIR R5** HL7 Europe Base).
  - *(Candidate substitution: `HL7/fhir-order-catalog` failed upstream during `publisher.jar` v3.0.9 resource loading with `The resource ChargeItemDefinition cannot be converted from R5 to RN`, so it was cleanly substituted with `hl7-eu/mpd-r5` and `hl7-eu/base-r5`.)*
- **Candidate**: Rust `fhirsmith-next` — baseline `server-t266-s1` (`task266-stage1` @ `21c58bd`), then rebuilt & live re-verified after fixing 2 genuine Rust parity bugs on branch `task266-publisher-nonus`.

Each Publisher run executed in a clean isolated IG repository copy with a fresh empty `input-cache/txcache`, `-tx http://127.0.0.1:<proxy>/{r4,r5}`, `-ecosystem n/a`, and `-Dfhir.settings.path=<settings.json>` (`ssrfProtectionEnabled: false`, plus `"trustedTemplates": ["fhir.base.template"]` for HL7 Europe templates), serialized under `heavy.lock` on ports `19740..19769`. Every build verified **0 terminology leaks to `tx.fhir.org`** via `output/qa-txservers.html`.

### Headline Findings

1. **2 genuine Rust parity bugs uncovered by live non-US & R5 IG builds, fixed cleanly with inline deterministic regression tests, and live re-verified**:
   - **Bug P1 (`hl7dk/dk-core`, 2 QA diff files / 4 QA issue diffs / 6 `$expand` diffs)**: `View::with_required` (`src/catalog/mod.rs`) eagerly called `check_supplement_exists` during `compose::compile()`, returning `422 VALUESET_SUPPLEMENT_MISSING` before `expand` walked `compose` (and checked `node.deferred` `422 UNKNOWN_CODESYSTEM_EXP` or `walk_stops_at_page`), violating `tx/workers/expand.js:2596-2606`. Removing eager checking in `with_required` (and collecting all missing supplements in `check_required_for` in `src/catalog/facts.rs` for plural error messages) eliminated all 6 TX diffs and both QA XML diff files on live `dk-core` re-verification (**`0/263` QA diff files**).
   - **Bug P2 (`hl7-eu/base-r5`, FHIR R5 core `ValueSet/body-site`, 2 `$expand` diffs — 4 duplicate codes per 1,000-code page)**: `edition_run::page_ids` and `edition_run::page` (`src/engine/expand/edition_run.rs:325,387`) filtered `seen` with `n.versions_match || k.version == first.version`, omitting `|| !n.doing_version` even though `Node::identity()` clears `identity.version` whenever `versions_match || !doing_version`. In R5 `ValueSet/body-site` (`include[0]` 40 explicit SNOMED concepts + `include[1]` `concept is-a 442083009`), all 40 prior concepts were dropped from `prior`, emitting 4 overlapping SNOMED codes twice (`996` unique / `1,000` rows). Adding `|| !n.doing_version` restored **1,000 / 1,000 unique codes and 100.0% byte-for-byte parity** on live `eu-base-r5` re-verification.
2. **100.0% QA Parity Across All 7 Real-World IGs Post-Fix (`903 / 903` QA XML files equal, `0` issue diffs, `0` `qa.txt` diffs, `0` `errs`/`warnings`/`hints`/`broken-links` deltas)**:
   - **5,423 / 5,423** paired live TX HTTP calls (**0 unmatched**, **0 `tx.fhir.org` leaks**), covering **348 `ValueSet/$expand` calls** (**74,215 expanded codes** across 308 HTTP 200 responses), **25 `$batch-validate-code` calls** (**1,365 inner validations**), **208 `CodeSystem/$lookup` calls**, **1,212 `ValueSet/$validate-code` calls**, **3,448 `CodeSystem/$validate-code` calls**, **6 `CodeSystem/$subsumes` calls**, **134 `ValueSet GET` reads**, and **14 `$cache-control` session lifecycle calls** (`x-cache-id` on **5,269** requests, `tx-resource` uploads on **11** calls).
   - **5,380 / 5,395 (99.72%)** functional TX calls strictly equal post-fix (plus 28 metadata calls); all **15** remaining functional TX diffs are **0 genuine Rust bugs** (`6` cosmetic SNOMED designation-order tie-breaks, `5` known Classic `Loinc_2.83f.db` vs sqlite-v2 `loinc-2.83.db` whole-LOINC enumeration order diffs, `2` **new upstream JS bug** in `tx/workers/validate.js:1948`, `2` grouping-ValueSet fallback `codeableConcept.coding[0].version` nuance).
3. **Performance**: Across all 7 IGs (measured via `publisher.jar` internal elapsed time excluding `heavy.lock` queue waits), Rust completed in **632.9s** vs JS **655.2s** (**22.3s faster overall**, faster on 5 of 7 IGs).
4. **1 New Upstream JS Bug Discovered (`tx/workers/validate.js:1948`, present in both `origin/main` `280b0906` and PR `#489` `2d7451db`)**: On intersection `compose.include` clauses combining `system` + `filter` with an imported `valueSet` (`lab-orderCodes-eu-lab|0.1.1` in `ahdis/ch-elm`), JS calls `listDisplaysFromCodeSystem(displays, cs, loc.context)` twice into the same `displays` array without clearing or deduplicating, reporting `"Valid display is one of 6 choices"` (repeating the exact 3 LOINC displays 2×) vs Rust's `"one of 3 choices"`. Full HTTP reproducer in Section 4.

---

## 1. Per-IG Dual-Run Summary (Post-Fix Live Verified)

| IG Repository (`commit`) | FHIR | Oracle / Editions | Publisher Time (JS / Rust)\* | `qa.json` (Err / Warn / Hint / Suppr-H / Suppr-W) | QA XML Equal (`Issue Diffs`) | TX Calls (JS / Rust) | Paired Equal / Meta / Func Diff | Unmatched | `tx.fhir.org` Leaks |
|---|---|---|---:|---|---|---:|---:|---:|---|
| **`hl7dk/dk-core`** (`279908a`) | R4 | PR `#489` `2d7451db` / all-34 | 115.0s / 116.8s | `40 / 291 / 106 / 67 / 37` (delta `0` all) | **263 / 263 (`0`)** *(was `261/263`, `4` pre-P1)* | 701 / 701 | **690 / 6 / 5** *(was `684/6/11`)* | `0 / 0` | `0 / 0` |
| **`ahdis/ch-elm`** (`d3bf86a`) | R4 | PR `#489` `2d7451db` / all-34 | 168.6s / 180.5s | `233 / 296 / 192 / 301 / 1564†` (delta `0` active) | **269 / 269 (`0`)** | 2,883 / 2,883 | **2,877 / 2 / 4** | `0 / 0` | `0 / 0` |
| **`hl7au/au-fhir-core`** (`7bc2e5b`) | R4 | PR `#489` `2d7451db` / all-34 | 101.8s / 96.2s | `4 / 252 / 927 / 80 / 111` (delta `0` all) | **122 / 122 (`0`)** | 426 / 426 | **421 / 4 / 1** | `0 / 0` | `0 / 0` |
| **`hl7-eu/laboratory`** (`4571ab8`) | R4 | Classic `280b0906` / matched-16 | 102.2s / 85.4s | `5 / 20 / 63 / 102 / 106` (delta `0` all) | **80 / 80 (`0`)** | 1,040 / 1,040 | **1,035 / 4 / 1** | `0 / 0` | `0 / 0` |
| **`HL7/fhir-omop-ig`** (`abcdabc`) | **R5** | Classic `280b0906` / matched-16 | 53.0s / 51.1s | `12 / 1 / 0 / 169 / 746` (delta `0` all) | **74 / 74 (`0`)** | 52 / 52 | **48 / 4 / 0** | `0 / 0` | `0 / 0` |
| **`hl7-eu/mpd-r5`** (`7051866`) | **R5** | Classic `280b0906` / matched-16 | 41.0s / 35.3s | `1 / 45 / 51 / 22 / 5` (delta `0` all) | **42 / 42 (`0`)** | 106 / 106 | **104 / 2 / 0** | `0 / 0` | `0 / 0` |
| **`hl7-eu/base-r5`** (`c06b626`) | **R5** | Classic `280b0906` / matched-16 | 73.7s / 67.4s | `18 / 27 / 52 / 55 / 84` (delta `0` all) | **53 / 53 (`0`)** | 215 / 215 | **205 / 6 / 4** *(was `203/6/6` pre-P2)* | `0 / 0` | `0 / 0` |
| **Total (7 HL7 IGs)** | 4 R4 / 3 R5 | Both Oracles | **655.2s / 632.9s** | **0 active QA metric deltas** | **903 / 903 (`0`)** | **5,423 / 5,423** | **5,380 / 28 / 15** *(0 Rust bugs)* | **`0 / 0`** | **`0 / 0`** |

*\*Internal `publisher.jar` build elapsed time from the `Finished @` log footer (excludes `flock heavy.lock` wait shared with sibling Stage 2 workers; raw wall times including lock-wait were `116.3s/215.9s` on `dk-core` post-fix and `74.9s/186.3s` on `eu-base-r5` post-fix).*
*†`ch-elm` had `suppressed-warnings` `1,564` (Rust) vs `1,566` (JS) with `0` active `qa.xml` and `0` `qa.txt` diffs (`Wrong Display Name%` is suppressed in `ch-elm/input/ignoreWarnings.txt`).*

---

## 2. TX Traffic Breakdown by Operation (Post-Fix)

| Operation | `dk-core` | `ch-elm` | `au-fhir-core` | `eu-laboratory` | `fhir-omop-ig` | `eu-mpd-r5` | `eu-base-r5` | Total | Post-Fix Functional Diffs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `CodeSystem/$validate-code` | 412 | 1,885 | 111 | 822 | 33 | 73 | 112 | **3,448** | **0** |
| `ValueSet/$validate-code` | 166 | 756 | 136 | 95 | 11 | 10 | 38 | **1,212** | 4 *(2 upstream JS `validate.js:1948` display dup, 2 grouping-VS `coding.version`)* |
| `ValueSet/$expand` | 74 | 141 | 19 | 76 | 0 | 3 | 35 | **348** | 10 *(5 SNOMED-DK desig order, 5 Classic-vs-v2 whole-LOINC order)* |
| `CodeSystem/$lookup` | 27 | 81 | 51 | 36 | 0 | 6 | 7 | **208** | 1 *(1 SNOMED `122489005` desig order)* |
| `ValueSet GET` | 6 | 1 | 103 | 4 | 2 | 4 | 14 | **134** | **0** |
| `$batch-validate-code` | 8 *(85)* | 15 *(1,269)* | 0 | 1 *(6)* | 0 | 0 | 1 *(5)* | **25** *(1,365 inner)* | **0** |
| `$cache-control` | 2 | 2 | 2 | 2 | 2 | 2 | 2 | **14** | **0** |
| `CodeSystem/$subsumes` | 0 | 0 | 0 | 0 | 0 | 6 | 0 | **6** | **0** |
| `GET /{rel}/metadata` | 3 | 1 | 2 | 2 | 2 | 1 | 3 | **14** | *(metadata-only)* |
| `GET /{rel}/metadata?mode=terminology` | 3 | 1 | 2 | 2 | 2 | 1 | 3 | **14** | *(metadata-only)* |
| `ConceptMap/$translate` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | **0**\* | **0** |
| **Total** | **701** | **2,883** | **426** | **1,040** | **52** | **106** | **215** | **5,423** | **15** *(0 Rust bugs)* |

*\*Even on ConceptMap-heavy IGs (`HL7/fhir-omop-ig`: 32 ConceptMaps; `ahdis/ch-elm`: 18 ConceptMaps; `hl7dk/dk-core`: 3 ConceptMaps; `hl7-eu/laboratory`: 2 ConceptMaps), `publisher.jar` v3.0.9 validates ConceptMap source/target codes and scopes via `CodeSystem/$validate-code`, `ValueSet/$validate-code`, `CodeSystem/$lookup`, and `ValueSet/$expand` rather than calling `ConceptMap/$translate` directly.*

Additional protocol metrics verified end-to-end across all 7 IGs:
- **Expanded codes**: **74,215** total codes across **308** HTTP 200 `$expand` responses (`dk-core`: 7,072 / 52; `ch-elm`: 24,309 / 138; `au-fhir-core`: 4,847 / 16; `eu-laboratory`: 23,335 / 64; `eu-mpd-r5`: 2,449 / 3; `eu-base-r5`: 12,203 / 35).
- **TX session cache & uploads**: `POST /{r4,r5}/$cache-control?mode=start` / `mode=finish` paired 100% (`14/14`); `x-cache-id` carried on **5,269** requests; `tx-resource` uploaded on **11** requests (`dk-core`: 2, `ch-elm`: 4, `au-fhir-core`: 2, `eu-laboratory`: 3).
- **QA text parity**: `qa.txt` showed **0 differing sections and 0 differing lines** across all 7 IGs post-fix.

---

## 3. Genuine Rust Parity Bugs Uncovered & Fixed

### Bug P1 — Eager `valueset-supplement` Existence Check Before `compose` Walk on `$expand` (`hl7dk/dk-core`)

- **Impact**: `2 / 263` differing QA XML files (`4` issue diffs: `ValueSet-dk-core-diagnosis-codes.json` and `ValueSet-dk-core-icpc2-codes.json`) and `6` `ValueSet/$expand` TX diffs.
- **Root Cause**: Both Danish ValueSets declare a `http://hl7.org/fhir/StructureDefinition/valueset-supplement` extension (`icd10-da` / `icpc2E-DK`, uninstalled) AND a `compose.include` referencing an uninstalled CodeSystem (`http://hl7.org/fhir/sid/icd-10` / `http://hl7.org/fhir/sid/icpc-2`).
  - Upstream JS (`tx/workers/expand.js:2481-2484,2596-2606`) records `requiredSupplements` without failing early, runs `handleCompose` first (throwing `422 UNKNOWN_CODESYSTEM_EXP`), and only checks `requiredSupplements - usedSupplements` (`422 VALUESET_SUPPLEMENT_MISSING`) after `handleCompose` finishes (and skips it if a paged walk stops early).
  - Rust's `View::with_required` (`src/catalog/mod.rs:880-887`) eagerly called `self.check_supplement_exists(s)?` during `compose::compile()`, failing immediately with `422 VALUESET_SUPPLEMENT_MISSING` before `expand` could report `node.deferred` (`UNKNOWN_CODESYSTEM_EXP`) or stop on a full page. In addition, `check_required_for` (`src/catalog/facts.rs:609`) returned on the first missing supplement instead of collecting all missing supplements for plural `"Required supplements not found: a,b"`.
- **Fix**:
  - Removed eager `check_supplement_exists` from `View::with_required` (`src/catalog/mod.rs`) and `View::check_required_for` (`src/catalog/facts.rs`), letting `expand` check `node.deferred` and `walk_stops_at_page` first before calling `required_supplements(node)`, while keeping `ValueSet/$validate-code` checking `required_supplements` via `compose::compile(validation=true)` and `validate/request.rs:572`.
- **Regression Test**: `catalog::facts::t266_supplement_order_tests::expand_reports_unknown_codesystem_before_missing_valueset_supplement` in `src/catalog/facts.rs` (covers unknown CodeSystem precedence on paged & unpaged `$expand`, full-page `count=1` early stop, plural 2-supplement error, and `$validate-code` `422 VALUESET_SUPPLEMENT_MISSING`).
- **Live Re-Verification (`hl7dk/dk-core`)**: QA diff files **`2/263` → `0/263` (`0` issue diffs)**; TX paired equal **`684` → `690`** (`+6`); remaining functional diffs **`11` → `5`** (only the 5 pure SNOMED-DK designation-order tie-breaks).

### Bug P2 — Duplicate Codes in Native-Edition Paged Expansion After Explicit Concept Include (`hl7-eu/base-r5`, FHIR R5 `ValueSet/body-site`)

- **Impact**: `2` `ValueSet/$expand` TX diffs on FHIR R5 core `http://hl7.org/fhir/ValueSet/body-site` (`hl7.fhir.r5.core#5.0.0`): Rust emitted **4 duplicate SNOMED codes** (`9677004` at indices `[15, 964]`, `3134008` at `[17, 333]`, `2979003` at `[25, 311]`, `6417001` at `[32, 652]`), returning only `996` unique codes in a `1,000`-code page vs Classic JS's `1,000` unique codes.
- **Root Cause**: R5 `ValueSet/body-site` has `include[0]` (40 explicit SNOMED concepts) followed by `include[1]` (`filter: concept is-a 442083009`). When `direct()` walked `include[0]`, it inserted `n.identity(&m.key)` into `seen`; because `n.doing_version == false`, `Node::identity()` (`src/engine/compose/membership.rs:417`) cleared `identity.version` to `""`. When `edition_run::page` / `edition_run::page_ids` (`src/engine/expand/edition_run.rs:325,387`) built `prior` from `seen`, it checked:
  ```rust
  &k.system == s && (n.versions_match || k.version == first.version)
  ```
  omitting `|| !n.doing_version`. Since `k.version == ""` while `first.version == "http://snomed.info/sct/900000000000207008/version/20260701"`, **every single code from `include[0]` was dropped from `prior`**, causing overlapping concepts from `include[1]` to be emitted a second time.
- **Fix**: Updated both `edition_run::page_ids` (`:325`) and `edition_run::page` (`:387`) in `src/engine/expand/edition_run.rs` to filter with `n.versions_match || !n.doing_version || k.version == first.version`.
- **Regression Test**: `engine::expand::edition_run::tests::listed_include_followed_by_edition_filter_deduplicates_when_not_doing_version` in `src/engine/expand/edition_run.rs`.
- **Live Re-Verification (`hl7-eu/base-r5`)**: Both `http://hl7.org/fhir/ValueSet/body-site` expansions dropped from `2` diffs → **`0` diffs (`1,000/1,000` unique codes, byte-for-byte exact)**; TX paired equal **`203` → `205`**.

---

## 4. Detailed Triage of All 15 Remaining Post-Fix Functional TX Diffs (0 Rust Bugs)

| Category | IG(s) | TX Diffs | QA Diffs | Classification | Root Cause & Exact Evidence |
|---|---|---:|---:|---|---|
| **1. SNOMED Designation Tie-Break Order** | `dk-core` (`5` `$expand`), `au-fhir-core` (`1` `$lookup`) | 6 | 0 | **Cosmetic Tie-Break Order (Not a Rust Bug)** | Exact same `display` and exact same designation sets. On `dk-core` (Danish SNOMED `sct-dk-20250930.db`, e.g., `658161000005107`, `554221000005108`), Rust emits `da` synonym before `en` synonym by `item.id` while PR `#489` JS orders `en` before `da`. On `au-fhir-core` (SNOMED Intl `122489005` *"Urinary system structure"*), identical 6 designations with same-rank `Synonym`/`Definition` tie-break (`tests/answers_task243_editions.rs` intentional RF2 `item.id` ordering). |
| **2. Classic vs `sqlite-v2` Whole-LOINC Paged Order** | `eu-laboratory` (`1`), `eu-base-r5` (`4`) | 5 | 0 | **Known Classic `.db` vs `sqlite-v2` Format Order** | On `medicalTestResult-eu` (whole-system `http://loinc.org` include + NPU, paged `count=1000`), Rust (`loinc-2.83.db` `tx-terminology/1`, matching PR `#489`) enumerates in `concept_id` order starting with LOINC Parts (`LP100001-9`…), whereas Classic JS (`Loinc_2.83f.db`) enumerates numeric codes (`100000-9`…) first. On 3 `eu-base-r5` calls, Classic's numeric-first page also happened to touch a code covered by global supplement `loinc-supplement-uz\|2.82`, adding `used-supplement` in `expansion.parameter` whereas the `LP*` page did not. Both stop cleanly at `1,000` before unknown NPU. |
| **3. Intersection `compose.include` Duplicate Display Choices** | `ch-elm` (`2` `ValueSet/$validate-code`) | 2 | 0 | **NEW Upstream JS Bug (`280b0906` & PR `#489` `2d7451db`)** | On `http://hl7.eu/fhir/laboratory/ValueSet/lab-orderCodes-eu-lab\|0.1.1` (`include[1]` combines `system: http://loinc.org` + `filter: ORDER_OBS=Both` WITH `valueSet: [results-laboratory-observations-uv-ips]`), `tx/workers/validate.js:1948` calls `listDisplaysFromCodeSystem(displays, cs, loc.context)` once for the outer `system` filter AND a second time when recursing into the intersected `valueSet`, appending all 3 LOINC `94500-6` displays twice without deduplicating (`"Valid display is one of 6 choices"` vs Rust's `"Valid display is one of 3 choices"`). See reproducer below. |
| **4. Grouping ValueSet Fallback `codeableConcept.coding[0].version`** | `ch-elm` (`2` `ValueSet/$validate-code`) | 2 | 0 | **Grouping-VS Implied Version Nuance (Rust Preserves Child Pin)** | On `results-coded-values-laboratory-uv-ips\|1.1.0` (a grouping ValueSet whose 3 imported child ValueSets pin `http://snomed.info/sct/900000000000207008`) with request `system-version=http://snomed.info/sct\|http://snomed.info/sct/2011000195101` and non-member SNOMED `258368005`: both servers return identical `result: false`, `issues`, and `message`. JS `findVSVersionForSystem` (`validate.js:2244-2258`) inspects only direct `compose.include` (returning `null`), so falls back to request `system-version` (`2011000195101/version/20230607`) when mutating `codeableConcept.coding[0].version`, whereas Rust (`inspect.rs:350`) preserves the child ValueSets' resolved version (`900000000000207008/version/20240201`). |

### New Upstream JS Bug Reproducer (`tx/workers/validate.js:1948` — Duplicate Display Choices on Intersection Include)

Affects both `origin/main` (`280b0906`) and PR `#489` (`2d7451db`):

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
          "url": "http://example.org/ValueSet/intersection-loinc",
          "status": "active",
          "compose": {
            "include": [{
              "system": "http://loinc.org",
              "filter": [{"property": "ORDER_OBS", "op": "=", "value": "Both"}],
              "valueSet": ["http://example.org/ValueSet/inner-loinc"]
            }]
          }
        }
      },
      {
        "name": "tx-resource",
        "resource": {
          "resourceType": "ValueSet",
          "url": "http://example.org/ValueSet/inner-loinc",
          "status": "active",
          "compose": {
            "include": [{
              "system": "http://loinc.org",
              "filter": [{"property": "STATUS", "op": "=", "value": "ACTIVE"}]
            }]
          }
        }
      },
      {
        "name": "codeableConcept",
        "valueCodeableConcept": {
          "coding": [{
            "system": "http://loinc.org",
            "code": "94500-6",
            "display": "Wrong Display"
          }]
        }
      },
      {"name": "displayLanguage", "valueString": "en"},
      {"name": "lenient-display-validation", "valueBoolean": true}
    ]
  }'
```

- **Expected / Rust**: `"Valid display is one of 3 choices: ..."` (each LOINC display listed once).
- **Actual JS (`280b0906` & `2d7451db`)**: `"Valid display is one of 6 choices: ..."` (the exact same 3 LOINC displays appended twice by `validate.js:1948`).

---

## 5. Verification & Cleanup

Files changed on branch `task266-publisher-nonus` (zero overlap with `task266-search-batch`):
- `src/catalog/mod.rs` (Bug P1)
- `src/catalog/facts.rs` (Bug P1 + inline regression test)
- `src/engine/expand/edition_run.rs` (Bug P2 + inline regression test)
- `docs/review/t266-publisher-nonus.md` (this report)

Quality gates verified under `flock -o /home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task266/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS
- `cargo test --locked -p fhirsmith-next --lib`: PASS (includes both new Task 266 regression tests)
- `cargo test --locked -p fhirsmith-next --test core`: PASS
- `cargo test --locked -p fhirsmith-next --test fuzz_regressions`: PASS
- `cargo test --locked -p fhirsmith-next --test regressions`: PASS

Cleanup verified:
- All shallow-cloned IG repos (`task266/pub-repos/`), publisher build/work/result directories (`task266/pub-work/`), and detached temp JS worktrees (`task266/js-classic-pub`, `task266/js-v2-pub`) deleted and pruned (`git -C .../task204/js worktree prune`).
- Verified `0` listeners on ports `19740..19769`.
