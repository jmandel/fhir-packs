# Task 261 Track 1: Tier-2 National/Multilingual IG Sweep (All 34 Editions) & Post-`t260b` Recheck Report

## Executive Summary

We extended the reproducible HL7 FHIR Validator sweep harness ([`tools/ig_3way_sweep.py`](../../tools/ig_3way_sweep.py)) to support `--edition-set all` (loading all **34** non-empty `tx-terminology/1` SQLite editions in `editions-r4dev-final/`, including all 23 SNOMED CT national/international editions: AU, BE, CH `2023`/`2026`, DK, ES, SE, NL `2024`/`2026`, UK `2023`/`2026`, US `2023`–`2026`, Intl `2024`–`2026`, IPS, SNOMED-LOINC, Test; LOINC `2.81`–`2.83`; RxNorm; CPT; NDC; ICD-11 MMS/ICF/Foundation; OMOP; UNII), `--two-way`, configurable `--port-min`/`--port-max`, `--language`/`--result-tag`, and `-expansion-parameters` (`includeDesignations=true`) forwarding.

We then swept the remaining **11 unswept IGs** from `selected-igs.json` plus post-`t260b` rechecks of **R3 `#2 hl7.fhir.nl.zorgviewer`** and **`#19 ch.fhir.ig.ch-vacd`** (now with local Swiss SNOMED `2011000195101` loaded on both servers) — **13 unique real-world IGs (16 IG-language runs including `be.core` in `en`/`fr`/`nl` and `kr.core` in `en`/`ko`)**, spanning **FHIR R3, R4, and R5**, totaling **1,052 validated resources** and **3,837 live TX HTTP calls per server** (`0` unmatched calls across every IG and language pass):

1. **3-Way Matched-16 Sweep (6 IGs — R3/R4/R5: `#2 zorgviewer`, `#12 davinci-cdex`, `#14 sdoh-clinicalcare`, `#15 uv.sdc`, `#16 eu.hdr`, `#17 eu.base-r5`)**:
   - **Oracle**: Classic JS `origin/main` (`604b9c39`, mmap SNOMED v21 `.cache`, classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-#489 `rxnorm-v2`).
   - **Candidate 1**: PR `#489` `sqlite-v2` JS (`eb98d1dc`, unified `sqlite-v2:`).
   - **Candidate 2**: Rust `fhirsmith-next` (`server-t260b` @ `fce0eaa` baseline, then post-fix on `task261-tier2-ig-sweep`).
2. **Tier-2 All-34-Editions 2-Way Sweep (7 IGs + 3 extra multilingual passes — R4: `#19 ch-vacd`, `#20 au.core`, `#21 dk.core`, `#22 fr.core`, `#23 be.core` [`en`/`fr`/`nl`], `#24 cl.clcore` [`es`], `#25 kr.core` [`en`/`ko`])**:
   - **Reference**: PR `#489` `sqlite-v2` JS (`eb98d1dc`, all 34 `.db` editions).
   - **Candidate**: Rust `fhirsmith-next` (`server-t260b` @ `fce0eaa` baseline, then post-fix on `task261-tier2-ig-sweep`, all 34 `.db` editions).

### Headline Results

1. **Post-`t260b` R3 `#2 hl7.fhir.nl.zorgviewer` Confirmation**:
   - Confirmed that `b3adcbe` + `8e28bfb` eliminated **all 31 untagged ValueSet display diffs** (`700 -> 731` equal TX calls, `39 -> 8` functional diffs, **`114/115` OO-identical** with identical severity totals: `1,059` info / `753` warning / `817` error). The sole remaining OO diff is Classic JS repeating CPT `84999` display strings 6× vs Rust's 3 unique choices (`0` Rust bugs remain on R3 `zorgviewer`).
2. **3 Brand-New Genuine Rust Multilingual Display Bugs Discovered, Fixed, Tested & Live Re-Verified**:
   - **Fix #1 (`NO_KNOWN_DISPLAY` on native editions)**: `src/engine/validate.rs` — when a native edition (e.g. LOINC `LP72467-1` `PartName` in `cs-CZ`, surfaced in `#16 hl7.fhir.eu.hdr`) has `0` display-role designations in the requested language but `>= 1` non-display designations in that language, emit `NO_KNOWN_DISPLAY` listing those designations instead of `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR`.
   - **Fix #2 (UCUM ValueSet display fallback under non-English `displayLanguage`)**: `src/engine/validate.rs` — UCUM's own code display is in `'en'` (`tx/cs/cs-ucum.js:189`), so under non-English `displayLanguage` (`cs`, `da`, `es`, `fr-FR`, `ko` — surfaced across **5 IGs**: `#16 eu.hdr`, `#21 dk.core`, `#22 fr.core`, `#24 cl.clcore`, `#25 kr.core -ko`), select a matching ValueSet/supplement designation or fall back to language-less `ValueSet.compose.include.concept.display` (e.g. `"millimeter of mercury"`, `"day"`) before UCUM's English code display.
   - **Fix #3 (`ValueSet.compose.include.concept.display` trimming during `$validate-code`)**: `src/engine/validate.rs` — trim leading/trailing whitespace on `override_concept.display` (matching `tx/workers/worker.js:323` `c.display.trim()`), fixing `'Patient Consent '` vs `'Patient Consent'` on R4 core `ValueSet/consent-category` (`http://loinc.org#59284-0`) surfaced in `#22 hl7.fhir.fr.core`.
   - All 3 fixes are covered by permanent offline deterministic regression tests in [`tests/answers_task261_tier2_igs.rs`](../../tests/answers_task261_tier2_igs.rs) and **live re-verified** on all 5 affected IGs, eliminating **22 / 22 Rust TX diffs** and **4 / 4 Rust OO issue diffs**.
3. **Post-Fix Parity Across All 13 IGs (16 Runs, 1,052 Resources, 3,837 TX Calls)**:
   - **1,046 / 1,052 (99.43%)** resources `OperationOutcome`-identical (`0` Rust OO bugs).
   - **3,785 / 3,806 (99.45%)** non-metadata TX calls identical (`0` unmatched calls across all 16 runs; **10 of 16 runs hit 100.00% zero-diff TX + OO parity**, including `#12 davinci-cdex`, `#14 sdoh-clinicalcare`, `#15 uv.sdc`, `#17 eu.base-r5`, `#20 au.core` [AU SNOMED], `#21 dk.core` [DK SNOMED + `includeDesignations=true`], `#23 be.core` [BE SNOMED in `en`, `fr`, and `nl` + `includeDesignations=true`], and `#25 kr.core` [`en` and `ko`]).
   - **0 genuine Rust bugs remain**. All `21` remaining non-metadata TX diffs (`12` OO issue diffs) are 100% upstream JS bugs or known cosmetic differences.
4. **Brand-New Upstream FHIRsmith JS Bug Discovered in `#19 ch.fhir.ig.ch-vacd`**:
   - **`tx/workers/worker.js:325` (`c.designations` plural typo)**: `listDisplaysFromIncludeConcept` iterates `c.designations || []` (plural) instead of FHIR's `c.designation || []` (singular, unlike `expand.js:310`), silently dropping all `ValueSet.compose.include.concept.designation` entries during `$validate-code`! On Swiss `ch-vacd` (`DocumentEntry.typeCode|3.5.0`, SNOMED `#41000179103`), JS silently drops `'Impfdokument' (de-CH)` and `'document de vaccination' (fr-CH)` while Rust faithfully honors them (exact HTTP reproducer below). Same plural typo exists at `tx/workers/worker.js:315` (`listDisplaysFromConcept`).
5. **PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS Oracle (`604b9c39`)**:
   - Across all 6 matched-16 3-way IGs (**376 resources**, **1,976 TX calls**): **376 / 376 (100.00%)** `OperationOutcome`-identical (`0` issue diffs), **1,966** equal + **6** metadata-only + **4** non-metadata diffs (`0` semantic regressions — `3` SNOMED `$lookup` `rank==2` designation ordering diffs fixed in `fork/sqlite-v2-format-round2` `6b858b40`, plus `1` R3 `TerminologyCapabilities` volatile `date`).

---

## Alignment & Sweep Configuration

- **HGVS Offline Alignment**: Omitted `internal:hgvs` in JS and set `"hgvs_validation_url": null` in Rust (no HGVS calls occurred in these 13 IGs).
- **Edition Alignment**:
  - **3-Way (`--edition-set matched16`)**: Exact 16-edition matrix from `classic-oracle-setup.md`.
  - **Tier-2 (`--edition-set all`)**: All **34** non-empty `tx-terminology/1` `.db` files in `editions-r4dev-final/` (excluding 0-byte `sct-20260701.db`), with defaults pinned identically on both Rust and PR `#489` JS (`sct-intl-20260701.db` `!`, `loinc-2.83.db` `!` / `default_code_system_versions["http://loinc.org"] = "2.83"`, `rxnorm-03022026.db` `!`, `ndc-20261117-t1.db` `id: "x-ndc"`), newest versions ordered first.
- **Validator (`validator_cli.jar` v7.0.6)**: `-Xmx4g -Xss8m -ecosystem n/a -show-message-ids`, fresh isolated `-txCache` per run, forwarding IG `-sct <module_id>`, `-language <lang>`, `-display-issues-are-warnings` (for non-`en` languages), and `-expansion-parameters` (`includeDesignations=true` for `#19 ch-vacd`, `#21 dk.core`, `#23 be.core`), capped at `--max-examples 150`. Ports strictly `19600..19629`.

---

## Per-IG Results Tables

### Table 1: 3-Way Matched-16 Sweep (Classic JS `604b9c39` vs PR `#489` `sqlite-v2` JS `eb98d1dc` vs Rust)

| Rank | IG Package (`version`) | FHIR | Examples | TX Calls (C / V2 / R) | Rust vs Classic OO Equal (Iss Diffs) | Rust vs Classic TX Eq / Func | PR #489 V2 vs Classic OO Equal (Iss Diffs) | PR #489 V2 vs Classic TX Eq / Func |
|---|---|---|---:|---|---:|---|---:|---|
| #2 | `hl7.fhir.nl.zorgviewer` (`1.29.0`) *(post-`t260b`)* | 3.0.2 | 115 | 740 / 740 / 740 | 114/115 (2)* | 731 / 8* | **115/115 (0)** | 736 / 3 |
| #12 | `hl7.fhir.us.davinci-cdex` (`2.1.0`) | 4.0.1 | 71 | 69 / 69 / 69 | **71/71 (0)** | **67 / 0** | **71/71 (0)** | **68 / 0** |
| #14 | `hl7.fhir.us.sdoh-clinicalcare` (`3.1.0`) | 4.0.1 | 73 | 283 / 283 / 283 | **73/73 (0)** | **281 / 0** | **73/73 (0)** | **282 / 0** |
| #15 | `hl7.fhir.uv.sdc` (`4.0.0-ci-build`) | 4.0.1 | 54 | 419 / 419 / 419 | **54/54 (0)** | **417 / 0** | **54/54 (0)** | **418 / 0** |
| #16 | `hl7.fhir.eu.hdr` (`1.0.0`) *(baseline `t260b`)* | 4.0.1 | 42 | 383 / 383 / 383 | 41/42 (2) | 374 / 7 | **42/42 (0)** | 381 / 1 |
| #16 | `hl7.fhir.eu.hdr` (`1.0.0`) ***(post-fix)*** | 4.0.1 | 42 | 383 / 383 / 383 | **42/42 (0)** | **378 / 3**† | **42/42 (0)** | 381 / 1 |
| #17 | `hl7.fhir.eu.base-r5` (`2.1.0-ci`) | 5.0.0 | 21 | 82 / 82 / 82 | **21/21 (0)** | **80 / 0** | **21/21 (0)** | **81 / 0** |
| **Total (post-fix)** | **6 Matched-16 IGs (R3 + R4 + R5)** | **3/4/5** | **376** | **1,976 / 1,976 / 1,976** | **375/376 (2)** | **1,954 / 11** | **376/376 (0)** | **1,966 / 4** |

*(Metadata-only counts: Rust vs Classic `11` [`1` R3 + `2 × 5` R4/R5]; V2 vs Classic `6` [`1 × 6`]. `unmatched = +0/-0` on every IG.)*
*\* `#2 zorgviewer`: All 31 untagged-VS diffs from `t260` eliminated. Remaining `8` TX diffs (`1` OO diff): `2` upstream JS `MSG_EXPERIMENTAL`, `2` `MSG_RETIRED` issue ordering, `2` SNOMED `$lookup` `rank==2` ordering, `1` CPT `84999` 3-unique vs 6-duplicate display choices (`1` OO), `1` R3 `TerminologyCapabilities` metadata.*
*† `#16 eu.hdr` post-fix: All 4 Rust diffs (`1` `NO_KNOWN_DISPLAY` + `3` UCUM `cs`) eliminated (`42/42` OO equal). Remaining `3` TX diffs vs Classic (`2` vs V2): `2` upstream JS multi-include `UNKNOWN_CODESYSTEM_VERSION` message duplication + `1` SNOMED `$lookup` `52734007` `rank==2` ordering.*

---

### Table 2: Tier-2 All-34-Editions 2-Way Sweep (Rust vs PR `#489` `sqlite-v2` JS `eb98d1dc`, All 34 Editions Loaded)

| Rank | IG Package (`version`) | Language / Flags | SNOMED Edition | Examples | TX Calls (V2 / R) | Rust vs V2 OO Equal (Iss Diffs) | Rust vs V2 TX Eq / Func |
|---|---|---|---|---:|---|---:|---|
| #19 | `ch.fhir.ig.ch-vacd` (`7.0.0`) *(post-`t260b`, CH SCT loaded!)* | `auto` + `includeDesignations=true` | CH `2011000195101` (loaded) | 150 | 208 / 208 | 146/150 (8)‡ | 204 / 2‡ |
| #20 | `hl7.fhir.au.core` (`3.0.0-ci-build`) | `auto` (`en`) | AU `32506021000036107` (loaded) | 85 | 280 / 280 | **85/85 (0)** | **278 / 0** |
| #21 | `hl7.fhir.dk.core` (`3.8.0`) *(baseline)* | `auto` (`da` in examples) + `includeDesignations=true` | DK `554471000005108` (loaded) | 150 | 346 / 346 | **150/150 (0)** | 343 / 1 |
| #21 | `hl7.fhir.dk.core` (`3.8.0`) ***(post-fix)*** | `auto` + `includeDesignations=true` | DK `554471000005108` (loaded) | 150 | 346 / 346 | **150/150 (0)** | **344 / 0** |
| #22 | `hl7.fhir.fr.core` (`3.0.0-ballot`) *(baseline)* | `fr-FR` | FR `11000315107` (uninstalled) | 47 | 193 / 193 | 46/47 (2) | 180 / 11 |
| #22 | `hl7.fhir.fr.core` (`3.0.0-ballot`) ***(post-fix)*** | `fr-FR` | FR `11000315107` (uninstalled) | 47 | 193 / 193 | **47/47 (0)** | **184 / 7**§ |
| #23 | `hl7.fhir.be.core` (`2.2.0`) | `auto` (`en`) + `includeDesignations=true` | BE `11000172109` (loaded) | 12 | 19 / 19 | **12/12 (0)** | **17 / 0** |
| #23 | `hl7.fhir.be.core` (`2.2.0`) | `-language fr` + `includeDesignations=true` | BE `11000172109` (loaded) | 12 | 19 / 19 | **12/12 (0)** | **17 / 0** |
| #23 | `hl7.fhir.be.core` (`2.2.0`) | `-language nl` + `includeDesignations=true` | BE `11000172109` (loaded) | 12 | 19 / 19 | **12/12 (0)** | **17 / 0** |
| #24 | `hl7.fhir.cl.clcore` (`2.0.0-ci-build`) *(baseline)* | `es` | CL `21000325107` (uninstalled) | 32 | 113 / 113 | 31/32 (2) | 99 / 12 |
| #24 | `hl7.fhir.cl.clcore` (`2.0.0-ci-build`) ***(post-fix)*** | `es` | CL `21000325107` (uninstalled) | 32 | 113 / 113 | 31/32 (2)§ | **110 / 1**§ |
| #25 | `hl7.fhir.kr.core` (`3.0.0-ballot`) | `auto` (`en`) | Intl `900000000000207008` | 88 | 332 / 332 | **88/88 (0)** | **330 / 0** |
| #25 | `hl7.fhir.kr.core` (`3.0.0-ballot`) *(baseline)* | `-language ko` | Intl `900000000000207008` | 88 | 332 / 332 | **88/88 (0)** | 328 / 2 |
| #25 | `hl7.fhir.kr.core` (`3.0.0-ballot`) ***(post-fix)*** | `-language ko` | Intl `900000000000207008` | 88 | 332 / 332 | **88/88 (0)** | **330 / 0** |
| **Total (post-fix)** | **7 IGs (10 Multilingual Runs, R4)** | **en/de/fr/nl/da/es/ko** | **All 34 Editions** | **676** | **1,861 / 1,861** | **671/676 (10)** | **1,831 / 10** |
| **Grand Total (Tables 1+2, post-fix)** | **13 Unique IGs (16 Runs, R3 + R4 + R5)** | **—** | **Matched-16 + All-34** | **1,052** | **3,837 / 3,837** | **1,046/1,052 (12)** | **3,785 / 21** |

*(Tier-2 metadata-only counts: `2 × 10 = 20` [`CapabilityStatement` + `TerminologyCapabilities`]; `unmatched = +0/-0` on every run.)*
*‡ `#19 ch-vacd`: Loading local Swiss SNOMED (`2011000195101`) eliminated all 23 `UNKNOWN_CODESYSTEM` diffs / 139 OO diffs from Task 260! The only 2 remaining TX diffs (`4` resources / `8` OO diffs) are the brand-new upstream JS `tx/workers/worker.js:325` `c.designations` plural typo bug (see below).*
*§ `#22 fr.core` (`7` TX, `0` OO) and `#24 cl.clcore` (`1` TX, `1` resource / `2` OO): 100% caused by upstream JS `validate.js:1265` `findCodeSystem(..., noVParams=false)` emitting `UNKNOWN_CODESYSTEM` instead of `UNKNOWN_CODESYSTEM_VERSION` on uninstalled FR (`11000315107`) and CL (`21000325107`) SNOMED editions.*

---

## Genuine Rust Bugs Discovered, Fixed & Live Re-Verified

All 3 bugs were fixed surgically in [`src/engine/validate.rs`](../../src/engine/validate.rs), covered by 3 permanent offline deterministic regression tests in [`tests/answers_task261_tier2_igs.rs`](../../tests/answers_task261_tier2_igs.rs), and live re-verified on all 5 affected IGs (`#16 eu.hdr`, `#21 dk.core`, `#22 fr.core`, `#24 cl.clcore`, `#25 kr.core -ko`):

### 1. Native Edition Non-Display Designations Emitted `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR` Instead of `NO_KNOWN_DISPLAY`
- **Surfaced in**: `#16 hl7.fhir.eu.hdr` (`Bundle-DischargeBundle-Novak-Petr-Subsections.json`, 1 OO diff + 1 TX diff): `POST /r4/CodeSystem/$validate-code` with `http://loinc.org#LP72467-1`, `display="Discharge summary note"`, `displayLanguage="cs"`, `lenient-display-validation=true`.
- **Symptom**: `LP72467-1` has an `en-US` `DisplayName` (`'Discharge summary note'`) and a `cs-CZ` `PartName` (`role = NULL`, not a display-role designation: `'propouštěcí zpráva'`). Classic JS and PR `#489` JS (`tx/workers/validate.js:1706-1721`) compute `displayCount(workingLanguages, null, true) == 0` and `displayCount(workingLanguages, null, false) == 1`, emitting `NO_KNOWN_DISPLAY`: `"Wrong Display Name 'Discharge summary note' for http://loinc.org#LP72467-1. There is no known display for this code (for the language(s) 'cs'), only the designation 'propouštěcí zpráva' (cs-CZ)"`. Rust only computed `NO_KNOWN_DISPLAY` for `CodeSystem` JSON resources (`resource_choices`), not for native SQLite editions, emitting `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR`.
- **Fix** (`src/engine/validate.rs`): When `allowed` (display-role designations) is empty on a native edition with `!matches_language(default_language)` and no untagged base/VS display, check `designations()` for eligible non-display designations matching the requested language(s); if non-empty, populate `allowed` with them and set `checked.no_known_display = true`, `checked.display_unavailable = false`.
- **Result**: Eliminated 1/1 OO diff and 1/1 TX diff on `#16 hl7.fhir.eu.hdr`.

### 2. UCUM ValueSet `compose.include.concept.display` Shadowed Under Non-English `displayLanguage`
- **Surfaced in**: **5 IGs (19 TX diffs total)**: `#16 hl7.fhir.eu.hdr` (`cs`, 3 TX), `#21 hl7.fhir.dk.core` (`da`, 1 TX), `#22 hl7.fhir.fr.core` (`fr-FR`, 2 TX), `#24 hl7.fhir.cl.clcore` (`es`, 11 TX), `#25 hl7.fhir.kr.core -ko` (`ko`, 2 TX) — validating UCUM units (`mm[Hg]`, `d`, `cm`, `%`, `/min`, `kg/m2`, `kg`, `Cel`) against `ValueSet/ucum-vitals-common` or `ValueSet/units-of-time`.
- **Symptom**: Classic JS and PR `#489` JS (`tx/cs/cs-ucum.js:189` + `tx/library/designations.js:636-644`) tag UCUM's own code display as `'en'` and add `ValueSet.compose.include.concept.display` untagged (`language = null`). Under a non-English `displayLanguage` (`cs`/`da`/`es`/`fr-FR`/`ko`), `preferredDesignation(workingLanguages)` finds no match in that language and falls back to the language-less ValueSet concept display (`"millimeter of mercury"`, `"day"`, `"centimeter"`, etc.). Rust unconditionally set `provider_display = f.lookup_display.or(f.display())` for UCUM ahead of `override_concept.display()`, returning `"mm[Hg]"` / `"d"` instead.
- **Fix** (`src/engine/validate.rs`): For UCUM, run `crate::indexed::preferred_designation` over UCUM's `'en'` base display + designations, neutral supplement designations, untagged `override_concept.display`, and `override_concept.designations()`, falling back to UCUM's base display only if `preferred_designation` returns `None`.
- **Result**: Eliminated all **19/19** UCUM TX diffs across all 5 IGs (`#21 dk.core` and `#25 kr.core -ko` reached `0` diffs!).

### 3. Untrimmed `ValueSet.compose.include.concept.display` During `$validate-code`
- **Surfaced in**: `#22 hl7.fhir.fr.core` (`Consent-FRCoreConsentExample.json`, 1 OO diff + 2 TX diffs): `POST /r4/ValueSet/$validate-code` on `http://loinc.org#59284-0` (`display="Consent Document"`, `displayLanguage="fr-FR"`) against R4 core `http://hl7.org/fhir/ValueSet/consent-category|4.0.1` (whose `compose.include.concept.display` contains a trailing space: `"Patient Consent "`).
- **Symptom**: Both Classic JS and PR `#489` JS trim `c.display.trim()` in `tx/workers/worker.js:323` (`listDisplaysFromIncludeConcept`), returning `"display": "Patient Consent"` and `"Valid display is 'Patient Consent' (for the language(s) 'fr-FR')"`. Rust preserved the trailing space (`"Patient Consent "`).
- **Fix** (`src/engine/validate.rs`): Trim `override_concept.display` when constructing `override_concept` in `$validate-code` (leaving `$expand` untouched, matching `worker.js:323` vs `expand.js:308`).
- **Result**: Eliminated 1/1 OO diff and 2/2 TX diffs on `#22 hl7.fhir.fr.core` (`47/47` OO-identical!).

---

## Upstream FHIRsmith JS & PR `#489` Findings (with Exact HTTP Reproducers)

### Finding JS-1 (NEW): `tx/workers/worker.js:325` Plural `c.designations` Typo Silently Drops ValueSet Concept Designations in `$validate-code`
- **Affected**: `#19 ch.fhir.ig.ch-vacd` (`2` TX diffs, `4` resources / `8` OO issue diffs: `Bundle-E-D1-HCP1-C1.json`, `Composition-E-D1-HCP1-C1-Composition.json`, `Bundle-RDE01.json`, `Composition-RDE01-Composition-b.json`). Affects both Classic JS `604b9c39` and PR `#489` `sqlite-v2` JS `eb98d1dc`.
- **Root Cause**: In `tx/workers/worker.js:320-329`:
  ```js
  listDisplaysFromIncludeConcept(displays, c, vs) {
    if (c.display) {
      displays.baseLang = this.languages.parse(vs.language);
      displays.addDesignation(true, "active", '', '', c.display.trim());
    }
    for (let cd of c.designations || []) { // BUG: FHIR field is `c.designation` (singular)!
      displays.addDesignationFromConcept(cd);
    }
  }
  ```
  Contrast `tx/workers/expand.js:310`, which correctly uses `for (const cd of concept.designation || [])`. (The same `c.designations` plural typo also appears at `tx/workers/worker.js:315` in `listDisplaysFromConcept`.) As a result, JS silently ignores every `ValueSet.compose.include.concept.designation` during `$validate-code` — dropping Swiss German `'Impfdokument' (de-CH)` and French `'document de vaccination' (fr-CH)` from `http://fhir.ch/ig/ch-term/ValueSet/DocumentEntry.typeCode|3.5.0`.
- **Exact HTTP Reproducer**:
  ```http
  POST /r4/ValueSet/$validate-code HTTP/1.1
  Content-Type: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [
      {
        "name": "valueSet",
        "resource": {
          "resourceType": "ValueSet",
          "url": "http://fhir.ch/ig/ch-term/ValueSet/DocumentEntry.typeCode",
          "version": "3.5.0",
          "status": "active",
          "compose": {
            "include": [{
              "system": "http://snomed.info/sct",
              "concept": [{
                "code": "41000179103",
                "display": "Immunization record (record artifact)",
                "designation": [
                  {"language": "de-CH", "value": "Impfdokument"},
                  {"language": "fr-CH", "value": "document de vaccination"}
                ]
              }]
            }]
          }
        }
      },
      {
        "name": "codeableConcept",
        "valueCodeableConcept": {
          "coding": [{
            "system": "http://snomed.info/sct",
            "code": "41000179103",
            "display": "Immunization record"
          }]
        }
      },
      {"name": "displayLanguage", "valueCode": "de-CH"}
    ]
  }
  ```
- **Observed**:
  - **Rust (spec-correct)**: `Valid display is one of 2 choices: 'Impfdokument' (de-CH) or 'Immunization record (record artifact)' (for the language(s) 'de-CH')` (and accepts `'Impfdokument'` with `result: true`).
  - **JS (buggy)**: `Valid display is 'Immunization record (record artifact)' (for the language(s) 'de-CH')` (completely omits `'Impfdokument' (de-CH)`!).

### Finding JS-2: `tx/workers/validate.js:1265` `findCodeSystem(..., noVParams=false)` Hides Installed SNOMED Editions on Unknown Edition Request
- **Affected**: `#22 hl7.fhir.fr.core` (`7` TX diffs on uninstalled FR edition `11000315107`, `0` OO diffs), `#24 hl7.fhir.cl.clcore` (`1` TX diff + `1` resource / `2` OO diffs on uninstalled CL edition `21000325107`). Note that on `#19 ch-vacd`, loading local CH SNOMED (`2011000195101`) reduced this category from `23` TX / `139` OO diffs down to **`0`**.
- **Exact HTTP Reproducer**:
  ```http
  POST /r4/CodeSystem/$validate-code HTTP/1.1
  Content-Type: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [
      {"name": "coding", "valueCoding": {"system": "http://snomed.info/sct", "code": "836374004"}},
      {"name": "system-version", "valueUri": "http://snomed.info/sct|http://snomed.info/sct/21000325107"}
    ]
  }
  ```
  - **Rust (spec-correct)**: `UNKNOWN_CODESYSTEM_VERSION` listing the 23 installed SNOMED editions.
  - **JS (buggy)**: `UNKNOWN_CODESYSTEM` (`"A definition for CodeSystem 'http://snomed.info/sct' could not be found, so the code cannot be validated"`).

### Finding JS-3: Multi-Include `UNKNOWN_CODESYSTEM_VERSION` Message Duplication (>24 KB Bloat)
- **Affected**: `#16 hl7.fhir.eu.hdr` (`2` TX diffs, `0` OO diffs): `POST /r4/ValueSet/$validate-code` on `http://hl7.org/fhir/uv/ips/ValueSet/allergy-reaction-uv-ips|2.0.1` with coding `http://snomed.info/sct|http://snomed.info/sct/11000279109` (`#81950002` and `#418363000`).
- **Observed**: Both Classic JS and PR `#489` JS repeat `"A definition for CodeSystem 'http://snomed.info/sct' version 'http://snomed.info/sct/11000279109' could not be found..."` dozens of times in `message` and `issues` (bloating the response past 24 KB), whereas Rust deduplicates to 1 clean `UNKNOWN_CODESYSTEM_VERSION` issue.

### Finding JS-4 & PR `#489` Summary
- **JS-4 (`tx/workers/validate.js:90` `MSG_EXPERIMENTAL`)**: `2` TX diffs (`0` OO) in R3 `#2 zorgviewer` (already documented in Task 260).
- **JS-5 (CPT `84999` duplicate display choices)**: `1` TX diff (`1` resource / `2` OO) in R3 `#2 zorgviewer` — Classic repeats `'UNLISTED CHEMISTRY PROCEDURE'` 3× and `'Unlisted chemistry procedure'` 2× (6 choices) vs Rust's 3 unique choices.
- **PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS (`604b9c39`)**: `0` semantic regressions across all 6 matched-16 3-way IGs (`376/376` OO-identical, `1,966/1,970` non-metadata TX identical; the 4 diffs are 3 SNOMED `$lookup` `rank==2` designation ordering diffs fixed in `6b858b40` + 1 R3 `TerminologyCapabilities` volatile `date`).

---

## Complete Accounting of Remaining Post-Fix Non-Metadata TX Diffs (`21` Total Across 3,837 Calls)

| Category | Owner | TX Diffs | OO Issue Diffs | Affected IG(s) |
|---|---|---:|---:|---|
| `worker.js:325` `c.designations` plural typo | Upstream JS | 2 | 8 (4 res) | `#19 ch-vacd` |
| `validate.js:1265` `noVParams=false` on uninstalled SNOMED | Upstream JS | 8 | 2 (1 res) | `#22 fr.core` (7), `#24 cl.clcore` (1) |
| Multi-include `UNKNOWN_CODESYSTEM_VERSION` message duplication | Upstream JS | 2 | 0 | `#16 eu.hdr` |
| `validate.js:90` `MSG_EXPERIMENTAL` (`!source.experimental`) | Upstream JS | 2 | 0 | `#2 zorgviewer` |
| CPT `84999` 6-duplicate vs 3-unique display choices | Classic JS | 1 | 2 (1 res) | `#2 zorgviewer` |
| SNOMED `$lookup` `rank==2` designation order (Classic `.cache` vs Rust `(rank, item.id)`) | Cosmetic | 3 | 0 | `#2 zorgviewer` (2), `#16 eu.hdr` (1) |
| `MSG_RETIRED` informational issue ordering | Cosmetic | 2 | 0 | `#2 zorgviewer` |
| R3 `GET /r3/metadata?mode=terminology` server metadata `Parameters` | Metadata | 1 | 0 | `#2 zorgviewer` |
| **Genuine Rust bugs remaining** | **Rust** | **0** | **0** | **None (22 TX / 4 OO fixed!)** |
| **Total** | — | **21** | **12 (6 res)** | **Across 1,052 res / 3,837 TX calls** |

---

## Verification & Reproducibility

```bash
# 3-way matched-16 sweep (6 IGs)
python3 tools/ig_3way_sweep.py \
  --rust-bin /path/to/fhirsmith-next \
  --classic-js /path/to/js-classic-604b9c39 \
  --sqlite-v2-js /path/to/js-sqlite-v2 \
  --port-min 19600 --port-max 19629 \
  --edition-set matched16 \
  --ranks 2 12 14 15 16 17 \
  --max-examples 150 \
  --results-dir /path/to/results-3way

# Tier-2 all-34-editions 2-way sweep (7 IGs + extra multilingual passes)
python3 tools/ig_3way_sweep.py \
  --rust-bin /path/to/fhirsmith-next \
  --sqlite-v2-js /path/to/js-sqlite-v2 \
  --port-min 19600 --port-max 19629 \
  --edition-set all \
  --ranks 19 20 21 22 23 24 25 \
  --max-examples 150 \
  --results-dir /path/to/results-tier2
```

Checks run under `flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=~/hobby/.agent-scratch/fhirsmith-next/task261/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `python3 -m py_compile tools/ig_3way_sweep.py`: PASS
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings)
- `cargo test --locked --test answers_task261_tier2_igs --test answers_task260_qas_3way --lib`: PASS (0 failed)
