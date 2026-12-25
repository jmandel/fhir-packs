# Task 260 Track A: 3-Way Real-World `build.fhir.org/ig/qas.json` IG Sweep Report

## Executive Summary

We built a reproducible, resumable 3-way live HL7 FHIR Validator sweep harness ([`tools/ig_3way_sweep.py`](../../tools/ig_3way_sweep.py)) and ran `validator_cli.jar` v7.0.6 (`-ecosystem n/a`, `-show-message-ids`, fresh isolated `-txCache` per server/IG) across **14 diverse real-world FHIR Implementation Guides** selected from `build.fhir.org/ig/qas.json` (**1 FHIR R3 IG, 10 FHIR R4 IGs, 3 FHIR R5 IGs** — **1,328 clinical/example resources**, **4,108 live TX HTTP calls per server**) against three terminology servers aligned on the exact same **16 terminology editions** (`classic-oracle-setup.md`, HGVS disabled uniformly offline):

- **Oracle**: Classic JS `origin/main` (`604b9c39`, `snomed.load = "mmap"` over v21 `.cache`, classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-#489 `rxnorm-v2`).
- **Candidate 1**: PR `#489` `sqlite-v2` JS (`eb98d1dc`, unified `sqlite-v2:` over `editions-r4dev-final/*.db`).
- **Candidate 2**: Rust `fhirsmith-next` (`server-t259` @ `35b31df` baseline, then post-fix on `task260-qas-3way`).

### Headline Results

1. **PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS Oracle (`604b9c39`)**:
   - **1,328 / 1,328 (100.00%)** resources `OperationOutcome`-identical (`0` issue diffs across all 14 IGs).
   - **4,108 / 4,108** exact 1:1 TX HTTP request parity (`0` unmatched calls).
   - **0 semantic or functional regressions**. The only 4 TX response diffs across 4,108 calls are:
     - `1` R3 `GET /r3/metadata?mode=terminology` volatile `date` timestamp (metadata-only).
     - `3` SNOMED `$lookup` `param:designation` ordering diffs (`77386006`, `6797001`, `76248009`): **100% identical designation sets** (`13/13`, `7/7`, `6/6`), differing only in whether `Fully specified name` (`900000000000003001`) precedes or follows `Definition` (`900000000000550004`) among `rank == 2` non-preferred descriptions (exact HTTP reproducer and JS root cause below).

2. **Rust `fhirsmith-next` vs Classic JS Oracle (`604b9c39`)**:
   - **11 / 14 IGs achieved 100% `OperationOutcome` parity on baseline (`0` issue diffs)** — including **100.0% 3-way TX & OO parity (`0` diffs across all 3 servers)** on `#3 smart.who.int.immunizations` (ICD-11 + ATC), `#5 hl7.fhir.uv.emedicinal-product-info` (R5 UNII + EDQM), `#6 hl7.fhir.eu.imaging-r5` (R5 DICOM + LOINC), `#9 hl7.fhir.us.carin-bb` (CPT + NDC), `#13 hl7.fhir.us.pacio-adi`, and `#18 nictiz.nl.gbb` (NL SNOMED R4).
   - The baseline sweep surfaced **3 brand-new genuine Rust validation bugs** in FHIR R3 `#2 hl7.fhir.nl.zorgviewer` (orthogonal to the 8 bugs fixed in `task260-venv-mutator` `b3adcbe`):
     1. **Result flip (`false -> true`)**: `ValueSet/$validate-code` with `inferSystem=true` failed on incomplete (`fragment` / `example` / `not-present`) CodeSystems (`src/engine/validate.rs` + `src/engine/compose.rs`), failing on `https://www.iana.org/time-zones` (`Europe/Amsterdam`).
     2. **Missing `x-caused-by-unknown-system`**: `CodeSystem/$validate-code` on a multi-coding `CodeableConcept` where coding[0] is valid, other codings reference unknown systems, and another coding fails (e.g. wrong display, making overall `result=false`) omitted `x-caused-by-unknown-system` (`src/engine/validate.rs:4039`).
     3. **Spurious `codeableConcept.coding[i].version` mutation**: echoed `codeableConcept` injected the resolved catalog version onto an unversioned coding whose code was NOT found in a `fragment` / `not-present` CodeSystem (`UNKNOWN_CODE_IN_FRAGMENT`, `src/engine/validate.rs:4721`).
   - All 3 bugs were fixed surgically, covered by **5 deterministic offline regression tests** in [`tests/answers_task260_qas_3way.rs`](../../tests/answers_task260_qas_3way.rs), and **live post-fix re-verified on R3 `#2 hl7.fhir.nl.zorgviewer`**, restoring **4,108 / 4,108 (100.0%) 1:1 TX HTTP request parity** (`unmatched = +0/-0`), eliminating all `result`, `x-caused-by-unknown-system`, and `codeableConcept` version-mutation diffs (`700` equal TX calls, `94/115` OO equal; the remaining `31` display-choice diffs on `#2` are the untagged-VS-display fix already landed in `task260-venv-mutator` `b3adcbe`).
   - Additionally, the sweep uncovered **3 genuine upstream Classic JS bugs** in `tx/workers/validate.js` (also inherited by PR `#489` JS) where Rust follows the FHIR spec more accurately (`#4 uz.dhp.core` `MSG_EXPERIMENTAL` on `experimental: true` ValueSets, `#8 hl7.fhir.us.qicore` grouping ValueSet `null` overwritten by `false`, and `#19 ch.fhir.ig.ch-vacd` `findCodeSystem(..., noVParams=false)` hiding SNOMED versions on unknown edition `2011000195101`).

---

## 3-Way Alignment Setup

- **16 Aligned Editions** (exact 1-to-1 match across all 3 servers, from `classic-oracle-setup.md`):
  - SNOMED CT (6): Intl `20260701` (`!`), Intl `20250201`, US `20250901`, NL `20260930`, UK `20261021`, Test `20250909`
  - LOINC (2): `2.83` (`!`), `2.82`
  - RxNorm (1): `03022026` (`!`)
  - CPT `2023`, NDC `20261117`, ICD-11 `2026-01` (MMS + ICF + Foundation/Entity), OMOP `20240716`, UNII `2024-06-22`
- **Core + THO Packages**:
  - R3 (`/r3`): `hl7.fhir.r3.core#3.0.2` + `hl7.terminology.r3#6.2.0=tho` + R3 `ValueSet-ucum-common.json` + shared file resources
  - R4 (`/r4`): `hl7.fhir.r4.core#4.0.1` + `hl7.terminology#7.5.0=tho` + `config/replay.t1.local.json` file resources
  - R5 (`/r5`): `hl7.fhir.r5.core#5.0.0` + `hl7.terminology.r5#7.5.0=tho` + `config/replay.t1.local.json` R5 file resources (including DICOM)
- **HGVS Handling**: Omitted `internal:hgvs` in both JS servers and set `"hgvs_validation_url": null` in Rust (100% offline; Rust still treats `http://varnomen.hgvs.org` as an unconfigured built-in returning HTTP 503 vs JS HTTP 200 `UNKNOWN_CODESYSTEM` — isolated cleanly to 72 calls / 9 resources in `#1 fhir.nwgenomics.nhs.uk`).
- **Validator**: `validator_cli.jar` v7.0.6, `-Xmx4g -Xss8m -ecosystem n/a -show-message-ids`, forwarding IG SNOMED `-sct <module_id>` from `selected-igs.json`, capped at `--max-examples 150` stratified by terminology system & `resourceType`.

---

## Per-IG 3-Way Results Table (14 Real-World IGs, R3 / R4 / R5)

| Rank | IG Package (`version`) | FHIR | Examples | TX Calls (C / V2 / R) | Rust vs Classic OO Equal (Iss Diffs) | Rust vs Classic TX Eq / Func | PR #489 V2 vs Classic OO Equal (Iss Diffs) | PR #489 V2 vs Classic TX Eq / Func |
|---|---|---|---:|---|---:|---|---:|---|
| #1 | `fhir.nwgenomics.nhs.uk` (`2.3.2`) | 4.0.1 | 150 | 797 / 797 / 797 | 141/150 (194)* | 721 / 74* | **150/150 (0)** | **796 / 0** |
| #2 | `hl7.fhir.nl.zorgviewer` (`1.29.0`) *(baseline)* | 3.0.2 | 115 | 740 / 740 / 739 | 93/115 (46) | 695 / 43 (`-1`) | **115/115 (0)** | 736 / 3 |
| #2 | `hl7.fhir.nl.zorgviewer` (`1.29.0`) ***(post-fix)*** | 3.0.2 | 115 | **740 / 740 / 740** | **94/115 (43)**† | **700 / 39 (`0`)**† | **115/115 (0)** | 736 / 3 |
| #3 | `smart.who.int.immunizations` (`0.2.0`) | 4.0.1 | 150 | 206 / 206 / 206 | **150/150 (0)** | **204 / 0** | **150/150 (0)** | **205 / 0** |
| #4 | `uz.dhp.core` (`0.14.0`) | 5.0.0 | 150 | 366 / 366 / 366 | **150/150 (0)** | 331 / 33‡ | **150/150 (0)** | **365 / 0** |
| #5 | `hl7.fhir.uv.emedicinal-product-info` (`2.0.0-ballot`) | 5.0.0 | 74 | 67 / 67 / 67 | **74/74 (0)** | **65 / 0** | **74/74 (0)** | **66 / 0** |
| #6 | `hl7.fhir.eu.imaging-r5` (`1.0.0-ballot`) | 5.0.0 | 84 | 143 / 143 / 143 | **84/84 (0)** | **141 / 0** | **84/84 (0)** | **142 / 0** |
| #7 | `hl7.fhir.us.ecr` (`3.0.0-ballot`) | 4.0.1 | 94 | 572 / 572 / 572 | **94/94 (0)** | 568 / 2 | **94/94 (0)** | **571 / 0** |
| #8 | `hl7.fhir.us.qicore` (`8.0.0-ballot`) | 4.0.1 | 104 | 257 / 257 / 257 | **104/104 (0)** | 247 / 8 | **104/104 (0)** | **256 / 0** |
| #9 | `hl7.fhir.us.carin-bb` (`2.2.1`) | 4.0.1 | 42 | 258 / 258 / 258 | **42/42 (0)** | **256 / 0** | **42/42 (0)** | **257 / 0** |
| #10 | `hl7.fhir.us.ccda` (`2.1.0`) | 4.0.1 | 68 | 229 / 229 / 229 | **68/68 (0)** | 226 / 1 | **68/68 (0)** | **228 / 0** |
| #11 | `hl7.fhir.us.davinci-pct` (`2.0.2`) | 4.0.1 | 53 | 60 / 60 / 60 | **53/53 (0)** | 57 / 1 | **53/53 (0)** | **59 / 0** |
| #13 | `hl7.fhir.us.pacio-adi` (`2.0.0`) | 4.0.1 | 76 | 183 / 183 / 183 | **76/76 (0)** | **181 / 0** | **76/76 (0)** | **182 / 0** |
| #18 | `nictiz.nl.gbb` (`1.0.0-alpha.2`) | 4.0.1 | 18 | 22 / 22 / 22 | **18/18 (0)** | **20 / 0** | **18/18 (0)** | **21 / 0** |
| #19 | `ch.fhir.ig.ch-vacd` (`7.0.0`) | 4.0.1 | 150 | 208 / 208 / 208 | 53/150 (139)§ | 182 / 24§ | **150/150 (0)** | 206 / 1 |
| **Total (post-fix)** | **14 Real-World IGs (R3 + R4 + R5)** | **3/4/5** | **1,328** | **4,108 / 4,108 / 4,108** | **1,201/1,328 (376)** | **3,899 / 182** | **1,328/1,328 (0)** | **4,090 / 4** |

*\* `#1 nwgenomics`: All 9 differing resources (194 OO issue diffs) and 72/74 TX diffs are Rust returning HTTP 503 (`hgvs_validation_url: null`) vs JS HTTP 200 (`internal:hgvs` omitted); 0 non-HGVS OO diffs.*
*† `#2 zorgviewer` post-fix: 0 `result` diffs, 0 `x-caused-by-unknown-system` diffs, 0 `codeableConcept` version-mutation diffs, 0 unmatched calls; 31 of 39 remaining TX diffs are untagged ValueSet concept displays already fixed orthogonally in `task260-venv-mutator` (`b3adcbe`).*
*‡ `#4 uz.dhp.core`: All 33 TX diffs are upstream JS `validate.js:90` `MSG_EXPERIMENTAL` bug (0 OO diffs).*
*§ `#19 ch-vacd`: 23/24 TX diffs and all 139 OO diffs stem from upstream Classic JS `validate.js:1265` (`noVParams=false`) emitting `UNKNOWN_CODESYSTEM` on unconfigured Swiss SNOMED edition `2011000195101` instead of `UNKNOWN_CODESYSTEM_VERSION`.*

---

## Genuine Rust Bugs Discovered & Fixed (`task260-qas-3way`)

All 3 bugs are orthogonal to `task260-venv-mutator` (`b3adcbe`), fixed cleanly in `src/engine/validate.rs` and `src/engine/compose.rs`, covered by 5 offline tests in [`tests/answers_task260_qas_3way.rs`](../../tests/answers_task260_qas_3way.rs), and live-verified on `#2 hl7.fhir.nl.zorgviewer`:

### 1. `inferSystem=true` Failed on Incomplete (`fragment` / `example` / `not-present`) CodeSystems (Result Flip)
- **Surfaced in**: R3 `#2 hl7.fhir.nl.zorgviewer` (`POST /r3/ValueSet/$validate-code`, `inferSystem=true`, `code="Europe/Amsterdam"`, `valueSet.compose.include=[{system: "https://www.iana.org/time-zones"}]`, where `hl7.terminology.r3#6.2.0` defines `CodeSystem/IANATimeZoneDatabase` with `version="1.0.0"`, `content="not-present"`).
- **Symptom**: Rust returned `result: false` (`UNABLE_TO_INFER_CODESYSTEM` + `None_of_the_provided_codes_are_in_the_value_set_one`), producing 2 false validator errors and 1 unmatched follow-up call, whereas Classic JS (`validate.js:185-207`, `systemsForCode` -> `checkConceptSet`) and PR `#489` JS inferred `https://www.iana.org/time-zones` and returned `result: true`, `version: "1.0.0"`, and warning `UNKNOWN_CODE_IN_FRAGMENT`.
- **Root Cause**:
  1. `src/engine/validate.rs:230-249` only added `(s, v)` to `possible` when `view.fact(s, ver(v), code)` returned `Some(_)`, ignoring incomplete CodeSystems where code absence cannot be decided.
  2. `src/engine/compose.rs:3160` (`FilterPlan::Whole` in `Clause::accepts_local`) only exempted `cs["content"] == "fragment"` during validation instead of `matches!(cs["content"].as_str(), Some("fragment" | "example" | "not-present"))` (unlike `validate.rs:815`).
- **Fix**: Updated `validate.rs:240-260` to treat incomplete (`fragment | example | not-present`) CodeSystems as candidate matches subject to `n.accepts(&Key { ... })`, and aligned `compose.rs:3158-3165` to allow `fragment | example | not-present` on whole-system validation includes.

### 2. Missing `x-caused-by-unknown-system` on Multi-Coding `CodeSystem/$validate-code` When Overall Result Is `false`
- **Surfaced in**: R3 `#2 hl7.fhir.nl.zorgviewer` (2 calls: `POST /r3/CodeSystem/$validate-code` on a 5-coding `CodeableConcept` containing valid `loinc#8310-5`, 3 unknown local CodeSystems, and wrong-display `loinc#8716-3`).
- **Symptom**: Both Classic JS and Rust returned `result: false` with `warning/not-found` for the 3 unknown systems and `error/invalid` for the wrong display, but Rust omitted all 3 `x-caused-by-unknown-system` parameters (`valueUri` in R3 / `valueCanonical` in R4).
- **Root Cause**: `src/engine/validate.rs:4024-4036` (`if any_member && named != Some(system)`) downgraded the unknown-system issue to `warning` and appended to `messages`, but never emitted `x-caused-by-unknown-system` when `!valid`, diverging from `validate.js:1522` (`else if (!valid) result.addParamCanonical('x-caused-by-unknown-system', us)`).
- **Fix**: In `src/engine/validate.rs:4040-4051`, emit `x-caused-by-unknown-system` inside the `any_member && named != Some(system)` branch whenever `!valid` (suppressing it when `valid == true`, matching `validate.js:1525`).

### 3. Spurious `codeableConcept.coding[i].version` Mutation When Code Is Missing in a `fragment` / `not-present` CodeSystem
- **Surfaced in**: R3 `#2 hl7.fhir.nl.zorgviewer` (3 calls: `POST /r3/ValueSet/$validate-code` with `http://hl7.org/fhir/sid/icd-10-nl#T12.0` and `POST /r3/CodeSystem/$validate-code` with `http://hl7.org/fhir/sid/icd-9-cm#410.70` and `http://hl7.org/fhir/sid/icd-10-cm#I21.4`, all `content: "not-present"` in `hl7.terminology.r3#6.2.0`).
- **Symptom**: Rust echoed `"version": "2.1.1"` / `"3.0.0"` / `"2.0.1"` onto those unversioned codings in the output `codeableConcept`, whereas Classic JS and PR `#489` JS left `version` absent.
- **Root Cause**: `src/engine/validate.rs:4694` only gated `codeableConcept` version backfill on `!checked.missing_code` (which is only set for `content == "complete"`), not `checked.fragment_warning.is_none()`. In Classic JS (`validate.js:1328-1337`), `c.version = prov.version()` only executes in the `else` branch when `ctxt.context !== null` (code actually found).
- **Fix**: Added `&& checked.fragment_warning.is_none()` at `src/engine/validate.rs:4721`.

*(Note: 31 remaining `param:message` diffs in R3 `#2 zorgviewer` — trailing untagged ValueSet `compose.include.concept.display` omitted from `"Valid display is one of N choices"` — are already fixed orthogonally in `task260-venv-mutator` @ `b3adcbe` and intentionally not duplicated here.)*

---

## PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS Oracle (`604b9c39`) Findings

Across all **14 IGs**, **1,328 resources**, and **4,108 TX HTTP calls**, PR `#489` `sqlite-v2` JS achieved **100.00% `OperationOutcome` parity (`0` issue diffs)** and **0 semantic regressions**. The **only 3 non-metadata TX diffs** are all instances of a single cosmetic SNOMED `$lookup` designation ordering difference:

### Finding V2-1: SNOMED `$lookup` Non-Preferred Designation Order (`Fully specified name` vs `Definition`)
- **Affected Calls (3 / 4,108)**:
  - `#19 ch.fhir.ig.ch-vacd`: `POST /r4/CodeSystem/$lookup` (`http://snomed.info/sct` `#77386006`, 13/13 identical designations)
  - `#2 hl7.fhir.nl.zorgviewer`: `POST /r3/CodeSystem/$lookup` (`http://snomed.info/sct` `#6797001`, 7/7 identical designations; `#76248009`, 6/6 identical designations)
- **Exact HTTP Reproducer**:
  ```http
  POST /r4/CodeSystem/$lookup HTTP/1.1
  Content-Type: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [
      {"name": "system", "valueUri": "http://snomed.info/sct"},
      {"name": "code", "valueCode": "77386006"},
      {"name": "property", "valueCode": "designation"}
    ]
  }
  ```
- **Classic JS (`604b9c39`) vs PR `#489` `sqlite-v2` JS (`eb98d1dc`) Response Diff** (tail 3 of 13 `designation` parameters; set-wise identical):
  - **Classic JS**: `[10]` `Definition` (`"Patient currently pregnant"`), `[11]` `Definition` (`inactive`, `"Patient is currently pregnant."`), `[12]` `Fully specified name` (`"Pregnancy (finding)"`).
  - **PR `#489` `sqlite-v2` JS** (and Rust): `[10]` `Fully specified name` (`"Pregnancy (finding)"`), `[11]` `Definition` (`"Patient currently pregnant"`), `[12]` `Definition` (`inactive`, `"Patient is currently pregnant."`).
- **Root Cause**:
  - Classic JS (`tx/cs/cs-snomed.js:3542-3545`) places all non-preferred descriptions (FSNs `900000000000003001`, Definitions `900000000000550004`, acceptable synonyms) in the same lowest sort bucket (`otherPreferred + 1`) and preserves `.cache` `descriptionIndices` storage order via stable `Array.sort`.
  - PR `#489` `sqlite-v2` JS (`tx/sqlite-v2/snomed.js:194-201`) similarly places all non-preferred rows in bucket `rank == 2` and preserves SQLite `item` table row order (`a.i - b.i`), where the `sqlite-v2` importer (`tx/importers/sct-v2-common.js`) inserts FSN rows ahead of Definition rows.
- **Impact**: Purely cosmetic order of `rank == 2` designations in `$lookup`; zero impact on `$validate-code`, `$expand`, display selection, or validator `OperationOutcome`s.

---

## Classification of Remaining Non-Rust-Bug Diffs (Post-Fix)

Every remaining diff between Rust and Classic JS across the 14 IGs (`182` total TX diffs post-fix) falls into 6 clearly classified non-Rust-bug categories:

1. **Disabled HGVS HTTP 503 vs 200 (`72` TX diffs, `9` differing resources / `194` OO diffs in `#1 nwgenomics`)**:
   - With `internal:hgvs` omitted, JS treats `http://varnomen.hgvs.org` as an unknown CodeSystem (HTTP `200`, `UNKNOWN_CODESYSTEM`), whereas Rust with `"hgvs_validation_url": null` still recognizes HGVS as a built-in returning HTTP `503` (`"HGVS reference validation is unavailable: no validation endpoint configured"`, `src/catalog.rs:3777`).
2. **Upstream Classic JS Bug — `checkCanonicalStatus` Does Not Unwrap `source.jsonObj` (`35` TX diffs: `33` in R5 `#4 uz.dhp.core`, `2` in R3 `#2 zorgviewer`; `0` OO diffs)**:
   - `tx/workers/validate.js:65-90` unwraps `resource.jsonObj` but leaves `source` as a `ValueSet` wrapper object (which has no `.experimental` getter). Thus `!source.experimental` is always `true`, causing both Classic JS and PR `#489` JS to emit spurious `MSG_EXPERIMENTAL` when an `experimental: true` ValueSet references an `experimental: true` CodeSystem (`lab-pan-cs|0.14.0`). Rust (`resource["experimental"] == true && source["experimental"] != true`) is spec-correct.
3. **Upstream Classic JS Bug — `findCodeSystem(..., noVParams=false)` on Unknown SNOMED Edition (`23` TX diffs, `97` differing resources / `139` OO diffs in `#19 ch.fhir.ig.ch-vacd`)**:
   - Under `system-version: http://snomed.info/sct|http://snomed.info/sct/2011000195101` (uninstalled Swiss edition), `tx/workers/validate.js:1265` calls `findCodeSystem(ws, '', this.params, ..., noVParams=false)` to check "whether the system is known at all"; because `noVParams` is `false`, `determineVersionBase` re-applies `2011000195101`, returning `null` and emitting `UNKNOWN_CODESYSTEM` (`http://snomed.info/sct`) instead of `UNKNOWN_CODESYSTEM_VERSION` (`http://snomed.info/sct|http://snomed.info/sct/2011000195101`, listing valid editions). Rust accurately reports `UNKNOWN_CODESYSTEM_VERSION`.
4. **Untagged ValueSet Concept Display Choices (`31` TX diffs, `21` differing resources / `43` OO diffs in R3 `#2 zorgviewer`)**:
   - Already fixed orthogonally in `task260-venv-mutator` (`b3adcbe`, fix #5).
5. **Upstream Classic JS Bug — Grouping ValueSet `result = null` Overwritten by `false` (`5` TX diffs in `#8 hl7.fhir.us.qicore`; `0` OO diffs)**:
   - In `ValueSet/2.16.840.1.113762.1.4.1267.22` (imports SNOMED `20250301` [uninstalled -> `null`] followed by NCI Thesaurus [`false`]), `tx/workers/validate.js:887-904` overwrites `result = null` with `false` on the second include, emitting `x-unknown-system` + `"No valid coding was found for the value set"`. Rust correctly preserves `binding_unavailable` (`x-caused-by-unknown-system`).
6. **Other Known Minor / Cosmetic Diffs (`16` TX diffs total; `0` OO diffs except 1 CPT display-count text)**:
   - `7` upstream JS RxNorm unknown-version duplicate message + coding version mutation (`#7 us.ecr`: 2, `#8 us.qicore`: 3, `#10 us.ccda`: 1, `#11 us.davinci-pct`: 1).
   - `3` SNOMED `$lookup` designation ordering (`#19 ch-vacd`: 1, `#2 zorgviewer`: 2; Rust agrees with PR `#489` `sqlite-v2`).
   - `3` informational issue ordering (`#1 nwgenomics`: 1 `MSG_DRAFT_SRC_STATUS`, `#2 zorgviewer`: 2 `MSG_RETIRED`).
   - `1` BCP-47 `en-GB` ValueSet vs CodeSystem display precedence (`#1 nwgenomics`: `"English (Great Britain)"` vs `"English (United Kingdom)"`).
   - `1` CPT `84999` deduplicated display choices (`#2 zorgviewer`: Classic repeats `'UNLISTED CHEMISTRY PROCEDURE' (en)` 3× and `'Unlisted chemistry procedure' (en)` 2× for 6 choices vs Rust's 3 unique choices).
   - `1` R3 `GET /r3/metadata?mode=terminology` metadata `Parameters` diff (`#2 zorgviewer`: server version/date/listed systems).

---

## Verification & Reproducibility

```bash
python3 -m py_compile tools/ig_3way_sweep.py
python3 tools/ig_3way_sweep.py \
  --ranks 1 3 7 8 9 10 11 13 18 19 2 4 5 6 \
  --max-examples 150 \
  --results-dir /path/to/sweep-results
```

Rust checks run under `flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=~/hobby/.agent-scratch/fhirsmith-next/task260/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `python3 -m py_compile tools/ig_3way_sweep.py`: PASS
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings)
- `cargo test --locked --test answers_task260_qas_3way`: **5 / 5 PASS**
- `cargo test --locked --test ig_dual_run_fixes --test answers_task133 --test answers_task132 --lib`: **PASS (0 failed)**
