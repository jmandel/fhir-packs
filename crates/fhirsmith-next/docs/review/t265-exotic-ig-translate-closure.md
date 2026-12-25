# Task 265 Stage 2: Exotic / Non-Latin / R5 / R6 / ConceptMap-Heavy IG 3-Way Sweep + Deep `$translate` & Multi-Client `$closure` Adversarial Fuzz Report

## Executive Summary

We executed a 3-way differential campaign comparing **Classic JS Oracle** (`origin/main` @ `280b0906`, mmap SNOMED v21 `.cache` + classic providers), **PR `#489` `sqlite-v2` JS** (`fork/sqlite-v2-format-round2` @ `e8c35bc9`, unified `sqlite-v2:`), and **Rust `fhirsmith-next`** (baseline `server-t264b` @ `97de7f7` -> post-fix release build from `task265-exotic-trans`) across three complementary surfaces:

1. **Part 1 — 18 Brand-New Unswept Exotic / Non-Latin / R5 / R6 / ConceptMap-Heavy IGs (`26` IG-language runs, `1,187` validated resources, `2,338` live TX HTTP calls per server)**:
   - **16 R4 + R5 Matched-16 3-Way IGs** (`732` resources, `1,403` TX calls/server across Japanese `jp-core.r4`, Traditional Chinese `tw.gov.mohw.twcore` & `tw.gov.mohw.nricm.twcm`, Hebrew RTL `il.moh.mri.r4`, Norwegian `hl7.fhir.no.basis`, Danish `dk.ehealth.sundhed.fhir.ig.core`, French `ans.fhir.fr.tddui`, Czech `hl7.fhir.cz.img-order`, Dutch `nl.generiekefuncties.fhir`, New Zealand `fhir.org.nz.ig.base`, IHE `ihe.iti.mhd` & `ihe.rad.mado`, and R5 `hl7.fhir.uv.dicom-sr`, `hl7.fhir.uv.rwi-pharma`, `ihe.pharm.mpd`, `ee.fhir.spd`):
     - **16 / 16 IGs (`732 / 732` resources, `100.00%`)** achieved **zero `OperationOutcome` issue diffs** AND **zero non-metadata TX functional diffs** (`1,371 / 1,371` Rust vs Classic non-metadata TX calls equal; `1,387 / 1,387` PR `#489` V2 vs Classic non-metadata TX calls equal; `unmatched = +0/-0` on every IG).
     - *(Note: initial Nordic candidate `#5 hl7.fhir.fi.base` triggered an internal `validator_cli.jar` 7.0.6 JSON serialization error at byte 11,605,756 identically across all 3 servers, even at `--max-examples 35`, and was substituted cleanly by `#17 fhir.org.nz.ig.base`.)*
   - **2 FHIR R6 Ballot IGs (`6.0.0-snapshot1`) + Direct `/r6` HTTP Parity Suite**:
     - Discovered empirically that Classic JS `280b0906` and PR `#489` `e8c35bc9` do not yet support a `/r6` endpoint (`tx/library.js:1653`: `Error: Unsupported FHIR version: 6.0. Supported versions: R3, R4, R5`), whereas **Rust `fhirsmith-next` natively serves `/r6` (`fhirVersion: 6.0.0`)** with `hl7.fhir.r6.core#6.0.0-snapshot1`.
     - Validated `hl7.fhir.uv.clinical-study-protocol` (`58` examples, `237` TX calls) and `hl7.fhir.uv.imaging-service-request-ig` (`23` examples, `6` TX calls) with `validator_cli.jar` 7.0.6 (`81` resources, `243` TX calls/server): **81 / 81 (100.00%)** `OperationOutcome`-identical and **0** non-metadata TX functional diffs across Classic `/r5`, PR `#489` V2 `/r5`, Rust `/r5`, AND **Rust native `/r6`** (`81 / 81` OO-identical!). Direct Rust `/r6` vs Classic `/r5` HTTP checks (`metadata`, `ValueSet.compose.property`, `property=*`, R6 native `ConceptMap.group.element.comment`, `$validate-code`, `$lookup`, `$subsumes`, `$translate`): **9 / 9 pass**.
   - **8 Multilingual Tier-2 All-34-Editions Passes (`ja`, `zh`, `da`, `fr`, `nl`, `de`, `es`, `sv` — `374` resources, `692` TX calls/server)**:
     - **6 / 8** (`ja`, `da` w/ DK SNOMED, `fr`, `nl` w/ NL SNOMED, `es`, `sv` w/ SE SNOMED) achieved **100.00% zero-diff parity** out of the box.
     - **`#2 tw.gov.mohw.twcore -language zh`**: `60/60` OO equal, `1` TX diff — confirmed upstream JS `tx/workers/worker.js:325` `c.designations` plural typo (PR `#502`) dropping Chinese UCUM `d` designation (`天`) on `units-of-time`.
     - **`#9 hl7.fhir.cz.img-order -language de`**: surfaced **Genuine Rust Bug #6** (`src/engine/validate/display.rs` hardcoded `MIME` display fallback to `f.display()` instead of matching UCUM's `'en'`-base + language-less `ValueSet.compose.include.concept.display` fallback on `cz-logo-mime-types` `image/jpeg`). **Fixed, regression-tested, and live post-fix re-verified (`func: 1 -> 0`, `60/60` OO equal, `165/167` TX equal)!**

2. **Part 2A — Deep `$translate` / ConceptMap 3-Way Adversarial Fuzz Pass (`462` cases: `154` per release across `/r3`, `/r4`, `/r5` — `1,386` live calls)**:
   - Covered inline `tx-resource` ConceptMaps, `conceptMap` parameter, installed/instance ConceptMaps (`ConceptMap/102`, `cm-administrative-gender-v2`), implicit SNOMED CT association refsets (`?fhir_cm=`), SNOMED/LOINC/OMOP/ICD-11 edition maps, version pinning, scopes (`source`/`target`, `sourceScope`/`targetScope`, `#contained`), `reverse=true` & `targetCode`/`targetCoding`/`targetCodeableConcept`, all `unmapped` modes (`provided`, `use-source-code`, `fixed`, `fixed+valueSet`, `other-map` chains & cycles), `dependsOn` + `product` + `additionalAttribute`, full R3↔R4↔R5 equivalence/relationship matrix, `noMap` + comments + `modifierExtension`, multi-coding `CodeableConcept`, non-Latin UTF-8, **19 real-world IG ConceptMaps** (`hl7.fhir.uv.v2mappings`, `hl7.fhir.uv.omop`, `tw.gov.mohw.twcore`), JSON/XML/GET/form wire formats, and error cases.
   - **Uncovered 4 genuine Rust `$translate` bugs** (all fixed in `src/engine/translate.rs`, covered by offline regression tests in `tests/regressions/answers_task265_exotic.rs`, and live post-fix re-verified across R3/R4/R5):
     - **Bug #2**: `check_targets` failed with bogus `"Version inconsistent ...: <v> vs "` on canonical `group.target = "system|version"` (`tx/provider.js:205-213` splits `system|version` cleanly when `!version || v === version`).
     - **Bug #3**: Forward `sourceConcept.system` stripped `|version` from `group.source` (surfaced on real HL7 OMOP IG `EncounterAdmitSource|2.0.0`).
     - **Bug #4**: R4 `equivalence = "disjoint"` with no `code` was wrongly lifted to `noMap: true` + `sourceComment` (`xv-conceptmap.js:141-149` / FHIR `ConceptMap40_50` only lifts `unmatched`).
     - **Bug #5**: R3/R4 `group.unmapped.equivalence` was accepted even though R3/R4 has no `unmapped.equivalence` field (only R5 `relationship` or R5→R4 `extension-ConceptMap.group.unmapped.relationship`).
   - **Uncovered 1 brand-new PR `#489` `sqlite-v2` regression (`V2-NEW-1`, `3/3` releases R3/R4/R5)**:
     - `tx/sqlite-v2/implicit-resources.js:104-110` (`buildAssociationMap`) omits `sourceUri` / `targetUri` (`http://snomed.info/sct?fhir_vs`), unlike Classic JS `tx/cs/cs-snomed.js:5550-5551`, so unknown SNOMED codes on `?fhir_cm=` bypass the source-scope check and return `used-system` + `"No translations found"` instead of `"No ConceptMap ... has '...#999999999999' in scope"` (where Classic JS and Rust agree 100%).

3. **Part 2B — Multi-Client `$closure` 3-Way Adversarial Fuzz Pass (`44` scenarios with `closure.enabled = true` on Classic JS, PR `#489` V2 JS, and Rust across `/r4` & `/r5`)**:
   - Exercised 8-client colliding table creation races (`1 × 200`, `7 × 409`), 8-client concurrent unique table pipelines, 6-writer concurrent overlapping additions to a single shared table, concurrent cross-release `/r4 + /r5` writers on a shared table, SNOMED CT + LOINC + inline `is-a` vs `part-of` hierarchies, atomic rollback on invalid codes, `version=0..N` deterministic replay, duplicate-batch non-increment, `reset=true` (with/without concepts), `dispose=true`, protocol errors, and multilingual `displayLanguage`.
   - **Baseline**: `43 / 44` Rust vs Classic identical (`44 / 44` PR `#489` V2 vs Classic identical).
   - **Uncovered 1 genuine Rust `$closure` bug (Bug #1)**: `src/catalog/mod.rs` (`closure_displays`) fast-pathed `stored_displays()` for all specialized editions other than LOINC even when a non-English `displayLanguage` / `Accept-Language` was supplied, returning English SNOMED displays instead of Dutch (`nl`) preferred designations on SNOMED NL.
   - **Post-Fix Live Re-Verification**: **`44 / 44` (100.00%, `0` diffs)** across Classic JS `280b0906`, PR `#489` `e8c35bc9`, and fixed Rust!

---

## Part 1 — Exotic / Non-Latin / R5 / R6 / ConceptMap-Heavy IG Sweep

### Setup & Selection
- **Catalog**: Compact metadata saved at `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task265/exotic-igs.json` (`<10 KB`), excluding all 53 previously swept IGs from Tasks 259, 260, and 263.
- **JP Core Handling**: Selected published `jp-core.r4#1.1.1-rc` (`217 KB`, 41 examples — 40 UTF-8 Japanese, 71 ValueSets, 25 CodeSystems, `hl7.fhir.r4.core#4.0.1` dependency only — zero bloated LOINC npm dependencies; validated cleanly in ~11 s/server).
- **Servers**: Classic JS `origin/main` @ `280b0906` (`snomed.load = "mmap"` over v21 `.cache`), PR `#489` `sqlite-v2` JS @ `e8c35bc9` (unified `sqlite-v2:`), and Rust `server-t264b` (baseline) -> fixed `task265-exotic-trans` release binary. Ports strictly within `19740..19769`. `validator_cli.jar` v7.0.6 (`-ecosystem n/a -show-message-ids`, fresh isolated `-txCache`, `hgvs_validation_url: null`).

### Table 1: 3-Way Matched-16 Sweep (16 Completed Exotic R4 + R5 IGs)

| Rank | IG Package (`version`) | FHIR | Domain / Script | Examples | TX Calls (C / V2 / R) | Rust vs Classic OO Eq (Iss) | Rust vs Classic TX Eq / Func | PR #489 V2 vs Classic OO Eq (Iss) | PR #489 V2 vs Classic TX Eq / Func |
|---|---|---|---:|---:|---|---:|---|---:|---|
| #1 | `jp-core.r4` (`1.1.1-rc`) | 4.0.1 | Japanese (`ja`) | 41 | 64 / 64 / 64 | **41/41 (0)** | **62 / 0** | **41/41 (0)** | **63 / 0** |
| #2 | `tw.gov.mohw.twcore` (`1.0.0`) | 4.0.1 | Taiwan Core (`zh-TW`, 6 CM) | 98 | 356 / 356 / 356 | **98/98 (0)** | **354 / 0** | **98/98 (0)** | **355 / 0** |
| #3 | `tw.gov.mohw.nricm.twcm` (`1.0.0`) | 4.0.1 | Taiwan TCM (`zh-TW`, 5 CM) | 61 | 387 / 387 / 387 | **61/61 (0)** | **385 / 0** | **61/61 (0)** | **386 / 0** |
| #4 | `il.moh.mri.r4` (`0.1.0`) | 4.0.1 | Israel MRI (Hebrew RTL) | 23 | 8 / 8 / 8 | **23/23 (0)** | **6 / 0** | **23/23 (0)** | **7 / 0** |
| #6 | `hl7.fhir.no.basis` (`2.2.2`) | 4.0.1 | Norway Basis (`nb`/`no`) | 14 | 39 / 39 / 39 | **14/14 (0)** | **37 / 0** | **14/14 (0)** | **38 / 0** |
| #7 | `dk.ehealth.sundhed.fhir.ig.core` (`11.0.7`) | 4.0.1 | Denmark Core (`da`, 12 CM) | 24 | 8 / 8 / 8 | **24/24 (0)** | **6 / 0** | **24/24 (0)** | **7 / 0** |
| #8 | `ans.fhir.fr.tddui` (`2.4.0`) | 4.0.1 | France ANS TDDUI (`fr`) | 66 | 88 / 88 / 88 | **66/66 (0)** | **86 / 0** | **66/66 (0)** | **87 / 0** |
| #9 | `hl7.fhir.cz.img-order` (`1.0.0`) | 4.0.1 | Czech Imaging (`cs` + DICOM) | 64 | 167 / 167 / 167 | **64/64 (0)** | **165 / 0** | **64/64 (0)** | **166 / 0** |
| #10 | `nl.generiekefuncties.fhir` (`26.2.0`) | 4.0.1 | Netherlands (`nl`, NL SCT, 4 CM) | 55 | 53 / 53 / 53 | **55/55 (0)** | **51 / 0** | **55/55 (0)** | **52 / 0** |
| #11 | `ihe.iti.mhd` (`4.2.5`) | 4.0.1 | IHE ITI MHD (2 CM) | 63 | 64 / 64 / 64 | **63/63 (0)** | **62 / 0** | **63/63 (0)** | **63 / 0** |
| #12 | `ihe.rad.mado` (`1.0.1-current`) | 4.0.1 | IHE RAD MADO (DICOM) | 13 | 28 / 28 / 28 | **13/13 (0)** | **26 / 0** | **13/13 (0)** | **27 / 0** |
| #13 | `hl7.fhir.uv.dicom-sr` (`1.0.0`) | 5.0.0 | R5 DICOM SR (7 CM) | 29 | 26 / 26 / 26 | **29/29 (0)** | **24 / 0** | **29/29 (0)** | **25 / 0** |
| #14 | `hl7.fhir.uv.rwi-pharma` (`1.0.0-ballot`) | 5.0.0 | R5 Pharma Reg Workflow | 100 | 13 / 13 / 13 | **100/100 (0)** | **11 / 0** | **100/100 (0)** | **12 / 0** |
| #15 | `ihe.pharm.mpd` (`1.0.0-comment-3`) | 5.0.0 | R5 IHE Pharmacy MPD | 26 | 69 / 69 / 69 | **26/26 (0)** | **67 / 0** | **26/26 (0)** | **68 / 0** |
| #16 | `ee.fhir.spd` (`1.0.0`) | 5.0.0 | R5 Estonia SPD (`et`) | 16 | 24 / 24 / 24 | **16/16 (0)** | **22 / 0** | **16/16 (0)** | **23 / 0** |
| #17 | `fhir.org.nz.ig.base` (`3.2.0-ci-build`) | 4.0.1 | New Zealand Base (Māori/NZ) | 39 | 9 / 9 / 9 | **39/39 (0)** | **7 / 0** | **39/39 (0)** | **8 / 0** |
| **Total** | **16 Completed R4/R5 IGs (12 R4 + 4 R5)** | **4/5** | **16 Exotic Domains** | **732** | **1,403 / 1,403 / 1,403** | **732/732 (0)** | **1,371 / 0** | **732/732 (0)** | **1,387 / 0** |

*(Metadata-only counts: Rust vs Classic `32` [`2 × 16`]; V2 vs Classic `16` [`1 × 16`]; Rust vs V2 `32` [`2 × 16`]. `unmatched = +0/-0` on every IG. Initial candidate `#5 hl7.fhir.fi.base` `2.0.0` emitted malformed 11.6 MB JSON from `validator_cli.jar` 7.0.6 at char 11,605,756 identically across all 3 servers — `tx_calls = 213/213/213` at 84 examples and `105/105/105` at 35 examples — and was substituted by `#17 fhir.org.nz.ig.base`.)*

### Table 2: FHIR R6 Ballot IGs (`6.0.0-snapshot1`) & Direct `/r6` HTTP Suite

| IG Package (`version`) | FHIR | Examples | TX Calls (C/r5, V2/r5, R/r5, R/r6) | Rust `/r5` vs Classic `/r5` OO (TX Eq/Func) | PR #489 V2 `/r5` vs Classic `/r5` OO (TX Eq/Func) | Rust native `/r6` vs Classic `/r5` OO |
|---|---|---:|---|---|---|---|
| `hl7.fhir.uv.clinical-study-protocol` (`1.0.0-ballot2`) | `6.0.0-snapshot1` | 58 | 237 / 237 / 237 / 237 | **58/58 (0)** (`235 / 0`) | **58/58 (0)** (`236 / 0`) | **58/58 (0)** |
| `hl7.fhir.uv.imaging-service-request-ig` (`0.1.0`) | `6.0.0-snapshot1` | 23 | 6 / 6 / 6 / 6 | **23/23 (0)** (`4 / 0`) | **23/23 (0)** (`5 / 0`) | **23/23 (0)** |
| **Total (2 R6 IGs)** | **R6** | **81** | **243 × 4** | **81/81 (0)** (`239 / 0`) | **81/81 (0)** (`241 / 0`) | **81/81 (0)** |

- **Direct Rust `/r6` HTTP checks**: **9 / 9 pass** (`/r6/metadata` returns `fhirVersion: 6.0.0`; `ValueSet.compose.property`, `property=*`, R6 native `ConceptMap.group.element.comment`, `ConceptMap.group.unmapped` fixed, `reverse=true` rejection, SNOMED `$validate-code`/`$subsumes`, LOINC `$lookup` all match Classic `/r5` 100%).

### Table 3: Multilingual Tier-2 All-34-Editions Passes (`Rust` vs `PR #489 e8c35bc9`)

| Rank | IG Package | Language | National SNOMED Loaded | Examples | TX Calls (V2 / R) | OO Equal (Iss Diffs) | TX Eq / Func (Baseline -> Post-Fix) | Triage |
|---|---|---|---|---:|---|---:|---|---|
| #1 | `jp-core.r4` | `ja` | All 34 | 41 | 64 / 64 | **41/41 (0)** | **62 / 0** | Zero diffs |
| #2 | `tw.gov.mohw.twcore` | `zh` | All 34 | 60 | 207 / 207 | **60/60 (0)** | 204 / 1 | Upstream JS `worker.js:325` `c.designations` (PR `#502`, UCUM `d` -> `天`) |
| #6 | `hl7.fhir.no.basis` | `sv` | SE `45991000052106` | 14 | 39 / 39 | **14/14 (0)** | **37 / 0** | Zero diffs |
| #7 | `dk.ehealth.sundhed.fhir.ig.core` | `da` | DK `554471000005108` | 24 | 8 / 8 | **24/24 (0)** | **6 / 0** | Zero diffs |
| #8 | `ans.fhir.fr.tddui` | `fr` | All 34 | 60 | 88 / 88 | **60/60 (0)** | **86 / 0** | Zero diffs |
| #9 | `hl7.fhir.cz.img-order` | `de` | All 34 | 60 | 167 / 167 | **60/60 (0)** | 164 / 1 -> **165 / 0** | **Genuine Rust Bug #6** (`MIME` non-English fallback) — **fixed & live re-verified!** |
| #10 | `nl.generiekefuncties.fhir` | `nl` | NL `11000146104` | 55 | 55 / 55 | **55/55 (0)** | **53 / 0** | Zero diffs |
| #11 | `ihe.iti.mhd` | `es` | ES `449081005` | 60 | 64 / 64 | **60/60 (0)** | **62 / 0** | Zero diffs |
| **Total** | **8 Multilingual Passes** | **8 langs** | **All 34 Editions** | **374** | **692 / 692** | **374/374 (0)** | 674 / 2 -> **675 / 1** | **0 Rust bugs post-fix (1/1 remaining = upstream JS PR `#502`)** |

---

## Part 2 — Deep `$translate` / ConceptMap & Multi-Client `$closure` Adversarial Fuzz

### 2A. Deep `$translate` / ConceptMap 3-Way Results (`462` Cases Across R3, R4, R5)

| Release | Total Cases | Baseline Rust == Classic | Post-Fix Rust == Classic | PR #489 V2 == Classic | Eliminated Rust Diffs |
|---|---:|---:|---:|---:|---:|
| `/r3` | 154 | 140 / 154 | **147 / 154** | 153 / 154 | +7 |
| `/r4` | 154 | 138 / 154 | **145 / 154** | 153 / 154 | +7 |
| `/r5` | 154 | 118 / 154 | **121 / 154** | 153 / 154 | +3 |
| **Total** | **462** | **396 / 462** | **413 / 462** | **459 / 462** | **+17** |

#### Classification of Remaining Non-Bug `$translate` Differences (`49` Cases Post-Fix: `24 + 5 + 4 + 12 + 3 + 1 = 49`)
All `49` remaining post-fix Rust vs Classic JS differences fall into intentional capability/strictness differences or pre-existing pinned test contracts:
1. **R4 ConceptMaps (`equivalence` without `relationship`) sent directly to `/r5` (`24` cases on `/r5`)**: Classic JS rejects them (`400 invalid: ... has no relationship (R5 requires ConceptMap.group.element.target.relationship)`), whereas Rust cross-version-accepts R4 `equivalence` on `/r5`.
2. **`element.valueSet` / `target.valueSet` matching (`5` cases: `elem-vs-fwd` R3/R4/R5, `elem-vs-rev` R3/R4)**: JS disables `conceptMapValueSetMatching` by default in config, whereas Rust evaluates ValueSet-based ConceptMap elements directly.
3. **Contained ValueSets in ConceptMaps (`4` cases: `scope-contained-A` & `scope-contained-C` on R4 & R5)**: JS refuses `#contained` ValueSets inside ConceptMaps (`400 not-supported`), whereas Rust resolves them.
4. **Input / target validation strictness (`12` cases across R3/R4/R5: `err-coding-no-code`, `err-coding-no-system`, `missing-rel`, `unknown-rel`)**: Rust returns explicit `400 invalid` `OperationOutcome`s, whereas Classic JS silently returns `200 OK` `result: false`.
5. **Pinned SNOMED edition `?fhir_cm=` URL (`3` cases: `sct-implicit-same-as-intl-ver` across R3/R4/R5)**: Rust intentionally supports `<edition-uri>?fhir_cm=<refset>` (explicitly tested by `tests/editions/editions.rs:1467`), whereas Classic JS requires bare `http://snomed.info/sct?fhir_cm=<refset>`.
6. **PR `#492` R5 `equivalence` stripping (`1` case: `r5-mod-eq-inexact` on `/r5`)**: Classic JS `280b0906` (`tx/xversion/xv-parameters.js:50-53`, PR `#492`) now strips legacy R4 `equivalence` parts from R5 `$translate` matches, whereas existing Rust test `tests/regressions/answers_task241_vcl_translate.rs:335` (`r5_translate_emits_equivalence_part_from_old_equivalence_modifier_extension`, outside this task's file ownership) still pins the pre-PR-#492 emission. Recommended follow-up: align both `src/engine/translate.rs:492` and `answers_task241_vcl_translate.rs:335` with PR `#492`.

### 2B. Multi-Client `$closure` 3-Way Results (`44` Scenarios Across `/r4` & `/r5`)

| Scenario Group | Count | Baseline Rust == Classic | Post-Fix Rust == Classic | PR #489 V2 == Classic |
|---|---:|---:|---:|---:|
| Protocol validation (`GET` 405, missing/empty/whitespace/>64-char name, unknown table, invalid combos, `dispose`) | 12 | 12 / 12 | **12 / 12** | 12 / 12 |
| SNOMED CT incremental adds, duplicates, atomic rollback on unknown code, `version=0..N` & invalid resync | 15 | 15 / 15 | **15 / 15** | 15 / 15 |
| Cross-release shared table (`/r4` <-> `/r5` equivalence vs relationship) | 4 | 4 / 4 | **4 / 4** | 4 / 4 |
| Inline CodeSystems (`is-a` vs `part-of`), LOINC, multi-system, `reset=true` with concepts | 7 | 7 / 7 | **7 / 7** | 7 / 7 |
| **Concurrent multi-client** (8-way colliding create, 8-way unique tables, 6-writer shared table, 4-writer `/r4+/r5` shared table) | 4 | 4 / 4 | **4 / 4** | 4 / 4 |
| Multilingual `displayLanguage=nl` on SNOMED NL | 2 | 1 / 2 | **2 / 2** | 2 / 2 |
| **Total** | **44** | **43 / 44** | **44 / 44 (100%)** | **44 / 44 (100%)** |

---

## Genuine Rust Bugs Fixed, Tested & Live Re-Verified (6 Fixes)

All 6 fixes are covered by deterministic offline regression tests in [`tests/regressions/answers_task265_exotic.rs`](../../tests/regressions/answers_task265_exotic.rs) (registered in [`tests/regressions/main.rs`](../../tests/regressions/main.rs)):

1. **`$closure` ignored `displayLanguage` / `Accept-Language` on multilingual SNOMED CT & non-LOINC editions ([`src/catalog/mod.rs`](../../src/catalog/mod.rs))**:
   - *Symptom*: `display-lang-nl-add` (`displayLanguage=nl` on SNOMED NL) returned English `"Type 2 diabetes mellitus"` / `"Diabetes mellitus"` instead of Dutch `"diabetes mellitus type 2"` / `"diabetes mellitus"` returned by both Classic JS and PR `#489` V2 JS.
   - *Fix*: In `View::closure_displays`, only fast-path `stored_displays()` when `self.langs.iter().all(|l| l == "*")` (no specific language requested); any explicit language resolves preferred designations through `self.facts(...)` matching `tx/workers/closure.js:480-483`.
   - *Verification*: Offline test `closure_honors_display_language_on_multilingual_snomed_edition` + live post-fix 3-way `$closure` suite **`44 / 44` (`0` diffs)**.

2. **`$translate` `check_targets` rejected canonical `group.target = "system|version"` ([`src/engine/translate.rs`](../../src/engine/translate.rs))**:
   - *Symptom*: `grp-tgt-sys-ver` (R3/R4/R5) returned `result: false, message: "Version inconsistent in http://example.org/fhir/CodeSystem/t265-tgt|2.0.0: 2.0.0 vs "`, whereas Classic JS `280b0906` (`tx/provider.js:205-213`) splits `system|version` cleanly when `c.version` is absent (`result: true`).
   - *Fix*: Split `system` on `'|'` in `check_targets()`, failing only when an explicit `c.version` conflicts with the pinned version; updated obsolete `main 84d41223` unit test in [`src/engine/translate/tests.rs`](../../src/engine/translate/tests.rs).
   - *Verification*: Offline test `translate_canonical_group_target_system_version_succeeds` + live post-fix 3-way `$translate` re-verify.

3. **`$translate` stripped `|version` from forward `sourceConcept.system` ([`src/engine/translate.rs`](../../src/engine/translate.rs))**:
   - *Symptom*: Surfaced on real HL7 OMOP IG ConceptMap `http://hl7.org/fhir/uv/omop/ConceptMap/EncounterAdmitSource|2.0.0` (`igcm-omop-13-hit`) and `grp-ver-match` across R3/R4/R5: Rust emitted `admit-source` instead of `admit-source|2.0.0` (`tx/workers/translate.js:587` preserves `g.source`).
   - *Fix*: Preserve `field(g, from)` in `in_sys` for forward matches.
   - *Verification*: Offline test `translate_forward_source_concept_preserves_group_source_version` + live post-fix 3-way `$translate` re-verify.

4. **`$translate` wrongly lifted R4 `equivalence = "disjoint"` (no `code`) to `noMap: true` ([`src/engine/translate.rs`](../../src/engine/translate.rs))**:
   - *Symptom*: `r4-eq-disjoint` (R3/R4) emitted `noMap: true` + `sourceComment` instead of `concept: {system}`, `equivalence: "disjoint"`, and `targetComment`. Per FHIR R4→R5 `ConceptMap40_50` and `tx/xversion/xv-conceptmap.js:141-149`, ONLY R4 `equivalence = "unmatched"` without a code lifts to `noMap: true`.
   - *Fix*: Restrict `noMap: true` lifting to `unmatched` (or R5 `not-related-to` without R4 `equivalence`), emitting regular `{system}` + `rel` + `extra` for codeless `disjoint`.
   - *Verification*: Offline test `translate_r4_disjoint_without_code_is_not_converted_to_nomap` + live post-fix 3-way `$translate` re-verify.

5. **`$translate` read invalid R3/R4 `group.unmapped.equivalence` ([`src/engine/translate.rs`](../../src/engine/translate.rs))**:
   - *Symptom*: R3/R4 `group.unmapped` has no `equivalence` element in FHIR (`tx/xversion/xv-conceptmap.js` only reads R5 `relationship` or R5→R4 `extension-ConceptMap.group.unmapped.relationship`). Reading `u.get("equivalence")` fabricated an `equivalence` part on `unmapped-*-rel-fwd`.
   - *Fix*: Check `u.get("relationship").is_some()` (plus R3/R4 `unmapped_relationship_ext(u)`), ignoring non-existent `u.equivalence`.
   - *Verification*: Offline test `translate_r4_unmapped_ignores_invalid_equivalence_field_but_reads_r5_extension` + live post-fix 3-way `$translate` re-verify.

6. **`ValueSet/$validate-code` MIME (`urn:ietf:bcp:13`) non-English fallback ignored `ValueSet.compose.include.concept.display` ([`src/engine/validate/display.rs`](../../src/engine/validate/display.rs))**:
   - *Symptom*: Surfaced live in `#9 hl7.fhir.cz.img-order -language de` (`cz-logo-mime-types`, `code: "image/jpeg"`, `displayLanguage: "de"`): Rust returned `"image/jpeg"` whereas JS returned `"JPEG image"` (from the ValueSet's language-less `compose.include.concept.display`, because `tx/cs/cs-mimetypes.js:451` tags MIME's own display as `'en'`, identical to UCUM).
   - *Fix*: Routed `crate::procedural::MIME` through the same `'en'`-provider + language-less `override_concept` `preferred_designation` selection block as `UCUM`.
   - *Verification*: Offline test `mime_valueset_validate_code_non_english_falls_back_to_valueset_concept_display` + live post-fix `#9 hl7.fhir.cz.img-order -language de` (`func: 1 -> 0`, `60/60` OO equal, `165/167` TX equal).

---

## PR `#489` `sqlite-v2` Finding & Exact HTTP Reproducer

### `V2-NEW-1`: `buildAssociationMap()` Omits `sourceUri` / `targetUri`, Bypassing Unknown-Code Scope Check on SNOMED `?fhir_cm=` Maps
- **Where**: `tx/sqlite-v2/implicit-resources.js:104-110` (`fork/sqlite-v2-format-round2` @ `e8c35bc9`).
- **Compare Classic JS**: `tx/cs/cs-snomed.js:5550-5551` sets `sourceUri: '${this.system()}?fhir_vs'` and `targetUri: '${this.system()}?fhir_vs'` on every SNOMED CT historical association ConceptMap (`900000000000523009`, `526001`, `527005`, `530003`).
- **Impact**: Across R3, R4, and R5 (`3 / 3` releases), calling `$translate` on an implicit SNOMED association map with an unknown code returns `used-system` + `"No translations found"` on PR `#489` instead of failing the map's `sourceScope` check (`"No ConceptMap that translates from ... has 'http://snomed.info/sct#999999999999' in scope"`, where Classic JS and Rust agree 100%).
- **Exact HTTP Reproducer** (works on `/r3`, `/r4`, or `/r5`):
  ```http
  POST /r4/ConceptMap/$translate HTTP/1.1
  Content-Type: application/fhir+json
  Accept: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [
      {"name": "url", "valueUri": "http://snomed.info/sct?fhir_cm=900000000000527005"},
      {"name": "system", "valueUri": "http://snomed.info/sct"},
      {"name": "code", "valueCode": "999999999999"}
    ]
  }
  ```
- **Classic JS `280b0906` & Rust (`200 OK`)**: `{"parameter": [{"name": "message", "valueString": "No ConceptMap that translates from 'http://snomed.info/sct' ... has 'http://snomed.info/sct#999999999999' in scope"}, {"name": "result", "valueBoolean": false}]}`
- **PR `#489` `e8c35bc9` (`200 OK`)**: `{"parameter": [{"name": "used-system", "valueUri": "http://snomed.info/sct|..."}, {"name": "result", "valueBoolean": false}, {"name": "message", "valueString": "No translations found"}]}`
- **Suggested Fix in PR `#489`**: Add `sourceScopeUri: \`${factory.system()}?fhir_vs\`, targetScopeUri: \`${factory.system()}?fhir_vs\`` (or `sourceUri`/`targetUri`) to `buildAssociationMap()` in `tx/sqlite-v2/implicit-resources.js:104-110`.

---

## Upstream Classic JS (`280b0906`) Observations

- **Confirmed known PR `#502` (`tx/workers/worker.js:325` `c.designations` plural typo)**: surfaced in `#2 tw.gov.mohw.twcore -language zh` (`POST /r4/ValueSet/$validate-code` on `http://hl7.org/fhir/ValueSet/units-of-time` with `code: "d"`, `displayLanguage: "zh"` — Rust returns Chinese `"天"`, JS drops `zh` designation and returns `"days"`).
- **No `/r6` endpoint yet on Classic JS `280b0906` / PR `#489` `e8c35bc9`**: `tx/library.js:1653` throws `Unsupported FHIR version: 6.0. Supported versions: R3, R4, R5`, whereas Rust natively serves `/r6` (`6.0.0`).
- **No brand-new Classic JS `280b0906` semantic bugs** surfaced across all 18 exotic IGs (1,187 resources / 2,338 TX calls), 462 `$translate` cases, or 44 `$closure` scenarios!

---

## Verification & Cleanup Summary

- **Rust Checks (`flock -o heavy.lock` + `task265/target-shared`)**:
  - `cargo fmt --all -- --check`: PASS
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings)
  - `cargo test --locked --lib`: PASS (`540` unit tests + `11` `ecl-compile`, 0 failed)
  - `cargo test --locked --test core`: PASS (`91` passed, 0 failed)
  - `cargo test --locked --test regressions`: PASS (`276` passed including all `6` new tests in `answers_task265_exotic.rs`, 0 failed)
- **Cleanup**: Deleted both temp JS worktrees (`task265/js-classic-exotic`, `task265/js-v2-exotic`), ran `git -C .../task204/js worktree prune`, confirmed 0 listeners on ports `19740..19769`, and removed temp sweep/scratch directories (keeping only compact `task265/exotic-igs.json`, `<10 KB`).
