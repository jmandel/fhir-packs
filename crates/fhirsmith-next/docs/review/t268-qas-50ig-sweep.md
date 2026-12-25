# Task 268 Stage 2 (Track 2): 51-IG Unswept `build.fhir.org/ig/qas.json` 3-Way Sweep + 9-Language Multilingual Stress Report

## Executive Summary

Using the unified [`tools/ig_3way_sweep.py`](../../tools/ig_3way_sweep.py) + `tools/tx_harness/` harness (`validator_cli.jar` v7.0.6, `-ecosystem n/a`, `-show-message-ids`, fresh isolated `-txCache` per server/IG, `hgvs_validation_url: null` aligned offline across all servers), we scouted `https://build.fhir.org/ig/qas.json` strictly excluding all **76** previously swept/built IGs (Tasks 259, 260, 263, 265, plus Publisher Waves A/B) and swept **51 brand-new real-world HL7 Implementation Guides** (**42 FHIR R4 + 9 FHIR R5**, pushing cumulative real-world HL7 IGs swept past **120+**) across **60 IG-language runs** (**2,001 validated clinical/example resources**, **8,060 live TX HTTP calls per server**, `unmatched = +0/-0` on every single run):

1. **Batch 3A — 39-IG Matched-16 3-Way Sweep (`Classic JS 1fd53e86` Oracle vs `PR #489 sqlite-v2 JS 2d7451db` vs `Rust server-t268-s1` baseline → post-fix)**:
   - **30 R4 + 9 R5 IGs**, **1,272 resources**, **5,037 TX calls per server** across US Clinical/Payer/Da Vinci/CodeX/PACIO/Public Health, HL7 UV/WHO/IHE/DICOM, EU/Czech/Taiwan ConceptMap-heavy (`49` ConceptMaps in `tw.gov.mohw.csms`), and 9 FHIR R5 IGs (including `uz.dhp.integrations` with `43` ConceptMaps / `1,249` TX calls, `hl7.fhir.uv.tx-ecosystem`, `org.optimalhealth.healthyroute`, `zm-core`, `ee.fhir.vris`, `umcterminologies.org`, `hl7.fhir.uv.cardx-cied`, `botswana.hie.fhir`, `fhir.ig.trust.aitransparency`).
   - **PR `#489` `sqlite-v2` JS (`2d7451db`) vs Classic JS (`1fd53e86`)**: **39 / 39 IGs (`1,272 / 1,272` resources, `0` OO issue diffs) AND `4,998 / 4,998` (`0` functional TX diffs) — 100.00% IDENTICAL across all 39 IGs and 5,037 TX calls!**
   - **Rust vs Classic JS**: Baseline `1,266 / 1,272` OO equal (`6` issue diffs) / `37` TX func diffs → Post-fix **`1,272 / 1,272` (`100.00%`, `0` OO issue diffs across all 39 IGs!)** / `29` TX func diffs (`0` remaining Rust bugs: `27` known JS duplicate unknown-CS/version messages, `1` brand-new upstream Classic JS `findVSVersionForSystem` grouping-ValueSet bug `Finding JS-NEW-1`, and `1` un-re-run Bug Q2 `$lookup` instance).

2. **Batch 3B — 12-IG All-34-Editions National-SNOMED 2-Way Sweep (`PR #489 sqlite-v2 JS 2d7451db` vs `Rust`, CH/AU/BE/NL/SE/ES/AT/DE/PT)**:
   - **421 resources**, **1,423 TX calls per server**.
   - Baseline `409 / 421` OO equal (`24` issue diffs) / `19` TX func diffs → Post-fix **`413 / 421` OO equal (`16` issue diffs — `0` Rust bugs!)** / `10` TX func diffs:
     - All `16` remaining OO issue diffs are **upstream JS bugs** where Rust is spec-correct: `12` OO diffs (`5` TX diffs) in `#44 hl7.fhir.be.vaccination` from `tx/workers/worker.js:325` `c.designations` (PR `#502`, dropping `nl-BE` ValueSet designations and falsely rejecting `'Hepatitis B'`), and `4` OO diffs in `#49 de.medizininformatikinitiative.kerndatensatz.pro` from brand-new upstream JS bug **`Finding JS-NEW-2`** (`tx/workers/validate.js:1304` + `2885` `makeVsForCS`).

3. **Batch 3C — 9-Language Multilingual Stress Passes (`-language de, fr, nl, es, da, sv, it, zh, ja`, All-34-Editions 2-Way)**:
   - **308 resources**, **1,600 TX calls per server** across all 9 target languages.
   - Baseline `299 / 308` OO equal (`24` issue diffs) / `35` TX func diffs → Post-fix **`308 / 308` (`100.00%`, `0` OO issue diffs across all 9 languages!)** / `8` TX func diffs (`0` remaining Rust bugs: `2` upstream JS PR `#502` `fr-CH` unit designations, `1` JS `diagnostics` trace on `422`, `2` known JS duplicate unknown SNOMED edition, `3` un-re-run Bug Q2 `$lookup` instances).

4. **3 Genuine Rust Parity Bugs Discovered, Fixed, Offline-Tested & Live Post-Fix Re-Verified (`0` Remaining Rust Bugs)**:
   - **Bug Q1 (`src/engine/validate/display.rs`)**: Procedural `'en'`-base providers (`urn:ietf:bcp:47`, `urn:ietf:bcp:13`, `http://unitsofmeasure.org`) omitted `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK` on non-English `displayLanguage` (`#55 hl7.fhir.cz.order`: `6 OO / 4 TX -> 0 OO / 0 TX`).
   - **Bug Q2 (`src/edition/facts/mod.rs`)**: SNOMED CT `RankedTerm` ordering sorted within rank by SQLite insertion `item.id` instead of ascending numeric description SCTID (`item.external_id`, matching Classic `cs-snomed.js` and PR `#489` `6b858b40`). Wiped out **31 OO issue diffs and 45 TX diffs** across 8 IGs (`#2 pacio-pfe`, `#19 uv.pocd`, `#25 eu.eps`, `#26 eu.discharge-report`, `#42 au.smartforms`, `#44 be.vaccination`, `#47 cl.clips`, `#50 pt.obs-neonat`).
   - **Bug Q3 (`src/engine/validate/request.rs`)**: `ValueSet/$validate-code` message localization ignored `ValueSet.language` fallback when no HTTP `Accept-Language`/`Content-Language` header was present (`tx/workers/validate.js:315-316`; surfaced on `#47 hl7.fhir.cl.clips -language es`, dropping `#47 -es` from `24 OO / 27 TX -> 0 OO / 0 TX` together with Bug Q2!).

---

## Selection Notes & Alignment Setup

- **Catalog**: Compact metadata saved at `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task268/batch3-50igs.json` (`56.9 KB < 100 KB`), containing 50 primary IGs + 10 standby backups with **0 overlap** against all 76 previously swept/built IGs.
- **Standby Substitutions (2 upstream IG failures)**:
  - `#20 ihe.pcc.ips` timed out inside `validator_cli.jar` (`>300s`) and `#27 hl7.fhir.cz.ems` failed upstream `validator_cli.jar` dependency resolution on an unpublished IG dependency; both were cleanly substituted by 3 standby matched-16 3-way IGs (`#51 hl7.fhir.us.davinci-drug-formulary`, `#52 hl7.fhir.us.davinci-vbpr`, `#55 hl7.fhir.cz.order`), giving **39 completed 3-way IGs + 12 completed 2-way national-SNOMED IGs = 51 completed new HL7 IGs**.
- **Servers**:
  - **Classic JS Oracle**: `runs/tx-fuzz/js-upstream-main` @ `1fd53e86` (read-only), `snomed.load = "mmap"` over v21 `.cache`, matched 16 editions.
  - **PR `#489` `sqlite-v2` JS**: detached worktree of `fork/sqlite-v2-format-round2` @ `2d7451db` (`matched16` for Batch 3A; `all` 34 editions for Batches 3B & 3C).
  - **Rust**: baseline `server-t268-s1` (`task268-stage1` @ `6cd4f56`), then post-fix release binary built from `task268-qas-50ig`.
- **Hygiene**: Ports strictly `19710..19739`, `--max-examples 40` (stratified by terminology system & `resourceType`), persistent servers reused across each batch, per-IG unpacked files & `-txCache` deleted immediately after each IG. Disk stayed `>= 66 GiB` free throughout.

---

## Per-IG Results Tables

### Table 1: Batch 3A — 3-Way Matched-16 Sweep (39 New IGs: 30 R4 + 9 R5 — Classic JS `1fd53e86` vs PR `#489` `2d7451db` vs Rust)

| Rank | IG Package (`version`) | FHIR | Examples | TX Calls (C / V2 / R) | Rust vs Classic OO Eq (Iss Diffs) | Rust vs Classic TX Eq / Func | PR #489 V2 vs Classic OO Eq (Iss Diffs) | PR #489 V2 vs Classic TX Eq / Func |
|---|---|---|---:|---:|---|---|---|---|
| #1 | `hl7.fhir.us.quality-core` (`1.0.0-ballot`) | 4.0.1 | 40 | 114 | **40/40 (0)** | **112 / 0** | **40/40 (0)** | **113 / 0** |
| #2 | `hl7.fhir.us.pacio-pfe` (`3.0.0-ballot`) *(re-verified)* | 4.0.1 | 40 | 128 | **40/40 (0)** | 125/1 → **126 / 0** | **40/40 (0)** | **127 / 0** |
| #3 | `hl7.fhir.us.pacio-toc` (`1.0.0`) | 4.0.1 | 40 | 165 | **40/40 (0)** | 154 / 9ᵃ | **40/40 (0)** | **164 / 0** |
| #4 | `hl7.fhir.us.codex-radiation-therapy` (`2.0.0`) | 4.0.1 | 40 | 197 | **40/40 (0)** | 182 / 13ᵃ | **40/40 (0)** | **196 / 0** |
| #5 | `hl7.fhir.us.cdc-opioid-cpg` (`1.0.0`) | 4.0.1 | 40 | 81 | **40/40 (0)** | **79 / 0** | **40/40 (0)** | **80 / 0** |
| #6 | `hl7.fhir.us.smp` (`1.0.0`) | 4.0.1 | 29 | 46 | **29/29 (0)** | 42 / 2ᵃ | **29/29 (0)** | **45 / 0** |
| #7 | `hl7.fhir.us.central-cancer-registry-reporting` (`2.0.0-ballot`) | 4.0.1 | 29 | 164 | **29/29 (0)** | 161 / 1ᵃ | **29/29 (0)** | **163 / 0** |
| #8 | `hl7.fhir.us.ndh` (`2.0.0-ballot`) | 4.0.1 | 40 | 46 | **40/40 (0)** | **44 / 0** | **40/40 (0)** | **45 / 0** |
| #9 | `hl7.fhir.us.pco` (`1.1.0`) | 4.0.1 | 40 | 98 | **40/40 (0)** | **96 / 0** | **40/40 (0)** | **97 / 0** |
| #10 | `hl7.fhir.us.davinci-crd` (`2.2.1`) | 4.0.1 | 18 | 46 | **18/18 (0)** | 43 / 1ᵇ | **18/18 (0)** | **45 / 0** |
| #11 | `hl7.fhir.us.davinci-dtr` (`2.2.0`) | 4.0.1 | 26 | 25 | **26/26 (0)** | **23 / 0** | **26/26 (0)** | **24 / 0** |
| #12 | `hl7.fhir.us.carin-rtpbc` (`2.0.0`) | 4.0.1 | 30 | 34 | **30/30 (0)** | **32 / 0** | **30/30 (0)** | **33 / 0** |
| #13 | `hl7.fhir.us.vr-common-library` (`2.0.0`) | 4.0.1 | 23 | 25 | **23/23 (0)** | **23 / 0** | **23/23 (0)** | **24 / 0** |
| #14 | `hl7.fhir.uv.cqm` (`3.0.0-ballot`) | 4.0.1 | 40 | 182 | **40/40 (0)** | **180 / 0** | **40/40 (0)** | **181 / 0** |
| #15 | `hl7.fhir.uv.crmi` (`3.0.0-ballot`) | 4.0.1 | 40 | 59 | **40/40 (0)** | **57 / 0** | **40/40 (0)** | **58 / 0** |
| #16 | `hl7.fhir.uv.cql` (`3.0.0`) | 4.0.1 | 40 | 47 | **40/40 (0)** | **45 / 0** | **40/40 (0)** | **46 / 0** |
| #17 | `hl7.fhir.uv.shc-vaccination` (`1.0.0`) | 4.0.1 | 26 | 11 | **26/26 (0)** | **9 / 0** | **26/26 (0)** | **10 / 0** |
| #18 | `hl7.fhir.uv.phd` (`2.0.1`) | 4.0.1 | 29 | 241 | **29/29 (0)** | **239 / 0** | **29/29 (0)** | **240 / 0** |
| #19 | `hl7.fhir.uv.pocd` (`1.0.0`) *(re-verified)* | 4.0.1 | 21 | 129 | **21/21 (0)** | 126/1 → **127 / 0** | **21/21 (0)** | **128 / 0** |
| #21 | `ihe.pcc.odh` (`1.0.1-current`) | 4.0.1 | 12 | 88 | **12/12 (0)** | **86 / 0** | **12/12 (0)** | **87 / 0** |
| #22 | `ihe.uk.iti.pam` (`0.1.0`) | 4.0.1 | 40 | 26 | **40/40 (0)** | **24 / 0** | **40/40 (0)** | **25 / 0** |
| #23 | `smart.who.int.ccc` (`0.1.0`) | 4.0.1 | 40 | 21 | **40/40 (0)** | **19 / 0** | **40/40 (0)** | **20 / 0** |
| #24 | `hl7.fhir.eu.imaging` (`1.0.0-ballot`) | 4.0.1 | 40 | 134 | **40/40 (0)** | **132 / 0** | **40/40 (0)** | **133 / 0** |
| #25 | `hl7.fhir.eu.eps` (`1.0.0-ci-build`) *(re-verified)* | 4.0.1 | 30 | 539 | **30/30 (0)** | 535/2 → **537 / 0** | **30/30 (0)** | **538 / 0** |
| #26 | `hl7.fhir.eu.discharge-report` (`1.0.0-ci-build`) | 4.0.1 | 40 | 373 | **40/40 (0)** | 368 / 3ᵃᶜ | **40/40 (0)** | **372 / 0** |
| #28 | `tw.gov.mohw.csms` (`0.4.0`, 49 CM) | 4.0.1 | 34 | 39 | **34/34 (0)** | **37 / 0** | **34/34 (0)** | **38 / 0** |
| #29 | `tw.gov.mohw.nhi.empd` (`0.2.3`) | 4.0.1 | 40 | 64 | **40/40 (0)** | **62 / 0** | **40/40 (0)** | **63 / 0** |
| #30 | `hl7.fhir.uv.tx-ecosystem` (`1.12.1-SNAPSHOT`) | 5.0.0 | 2 | 5 | **2/2 (0)** | **3 / 0** | **2/2 (0)** | **4 / 0** |
| #31 | `uz.dhp.integrations` (`0.13.1`, 43 CM) | 5.0.0 | 40 | 1,249 | **40/40 (0)** | **1,247 / 0** | **40/40 (0)** | **1,248 / 0** |
| #32 | `org.optimalhealth.healthyroute` (`0.2.0`) | 5.0.0 | 40 | 62 | **40/40 (0)** | **60 / 0** | **40/40 (0)** | **61 / 0** |
| #33 | `zm-core` (`0.3.0`) | 5.0.0 | 30 | 44 | **30/30 (0)** | **42 / 0** | **30/30 (0)** | **43 / 0** |
| #34 | `ee.fhir.vris` (`0.1.0`) | 5.0.0 | 40 | 102 | **40/40 (0)** | **100 / 0** | **40/40 (0)** | **101 / 0** |
| #35 | `umcterminologies.org` (`1.0.0`) | 5.0.0 | 10 | 38 | **10/10 (0)** | **36 / 0** | **10/10 (0)** | **37 / 0** |
| #36 | `hl7.fhir.uv.cardx-cied` (`2.0.0`) | 5.0.0 | 27 | 156 | **27/27 (0)** | **154 / 0** | **27/27 (0)** | **155 / 0** |
| #37 | `botswana.hie.fhir` (`1.0.0`) | 5.0.0 | 36 | 9 | **36/36 (0)** | **7 / 0** | **36/36 (0)** | **8 / 0** |
| #38 | `fhir.ig.trust.aitransparency` (`0.1.0`) | 5.0.0 | 40 | 43 | **40/40 (0)** | **41 / 0** | **40/40 (0)** | **42 / 0** |
| #51 | `hl7.fhir.us.davinci-drug-formulary` (`3.0.0-ballot`) | 4.0.1 | 25 | 54 | **25/25 (0)** | **52 / 0** | **25/25 (0)** | **53 / 0** |
| #52 | `hl7.fhir.us.davinci-vbpr` (`1.1.0`) | 4.0.1 | 35 | 21 | **35/35 (0)** | **19 / 0** | **35/35 (0)** | **20 / 0** |
| #55 | `hl7.fhir.cz.order` (`1.0.0`) *(re-verified)* | 4.0.1 | 40 | 132 | 34/40 (6) → **40/40 (0)** | 126/4 → **130 / 0** | **40/40 (0)** | **131 / 0** |
| **Total** | **39 Matched-16 IGs (30 R4 + 9 R5)** | **4/5** | **1,272** | **5,037 × 3** | **1,272/1,272 (0)** | **4,930 / 29** *(was 37)* | **1,272/1,272 (0)** | **4,998 / 0** |

*(Metadata-only counts: Rust vs Classic `78` [`2 × 39`]; V2 vs Classic `39` [`1 × 39`]; Rust vs V2 `78` [`2 × 39`]. `unmatched = +0/-0` on every IG. Rust vs V2 matches Rust vs Classic identically on all 39 IGs.)*
*ᵃ Known upstream JS multi-include duplicate `UNKNOWN_CODESYSTEM` / `UNKNOWN_CODESYSTEM_VERSION` messages + coding version mutation (`0` OO impact; `27` calls total across `#3`, `#4`, `#6`, `#7`, `#26`).*
*ᵇ Brand-new upstream Classic JS (`1fd53e86`) & PR `#489` (`2d7451db`) bug `Finding JS-NEW-1` (`tx/workers/validate.js:2244` `findVSVersionForSystem` fails to recurse into imported grouping ValueSets; `0` OO diffs).*
*ᶜ Includes `1` SNOMED `$lookup` `rank == 2` order diff (`#52734007`) eliminated by Bug Q2 (not re-run since 4 identical `$lookup` diffs in `#2`, `#19`, `#25` ×2 were live-verified `4 -> 0`).*

---

### Table 2: Batch 3B — All-34-Editions National-SNOMED 2-Way Sweep (12 New R4 IGs — PR `#489` `2d7451db` vs Rust)

| Rank | IG Package (`version`) | SNOMED / Locale | Examples | TX Calls (V2 / R) | Rust vs V2 OO Eq (Iss Diffs) | Rust vs V2 TX Eq / Func | Triage |
|---|---|---|---:|---:|---|---|---|
| #39 | `ch.fhir.ig.ch-epreg` (`1.0.1`) | CH `2011000195101` | 40 | 121 | **40/40 (0)** | **119 / 0** | Zero diffs |
| #40 | `ch.fhir.ig.ch-emr` (`1.0.0`) | CH `2011000195101` | 40 | 223 | **40/40 (0)** | 220 / 1 | JS `diagnostics` on `422` `CODESYSTEM_NOT_ENUMERABLE` |
| #41 | `ch.fhir.ig.ch-epr-fhir` (`6.0.0`) | CH `2011000195101` | 40 | 83 | **40/40 (0)** | 80 / 1 | JS `diagnostics` on `422` `CODESYSTEM_NOT_ENUMERABLE` |
| #42 | `csiro.fhir.au.smartforms` (`0.4.0`) *(re-verified)* | AU `32506021000036107` | 40 | 284 | 39/40 (2) → **40/40 (0)** | 281/1 → **282 / 0** | **Bug Q2 fixed & live re-verified (`0/0`)** |
| #43 | `hl7.fhir.be.patient-monitoring` (`0.1.0`) | BE `11000172109` | 40 | 223 | **40/40 (0)** | **221 / 0** | Zero diffs |
| #44 | `hl7.fhir.be.vaccination` (`1.1.3`) | BE `11000172109` | 40 | 42 | 34/40 (12) | 33 / 7 | 5 TX / 12 OO = upstream JS PR `#502` (`c.designations`); 2 `$lookup` = Bug Q2 |
| #45 | `nl.generiekefuncties.csd` (`1.0.0`) | NL `11000146104` | 34 | 48 | **34/34 (0)** | **46 / 0** | Zero diffs |
| #46 | `hl7se.fhir.base` (`1.1.0`) | SE `45991000052106` | 12 | 13 | **12/12 (0)** | **11 / 0** | Zero diffs |
| #47 | `hl7.fhir.cl.clips` (`1.0.0-ballot1`) *(re-verified)* | ES `449081005` | 32 | 138 | 29/32 (6) → **32/32 (0)** | 129/7 → **136 / 0** | **Bug Q2 fixed & live re-verified (`0/0`)** |
| #48 | `hl7.at.fhir.elga.ediag.r4` (`0.1.0`) | AT / DE | 40 | 49 | **40/40 (0)** | **47 / 0** | Zero diffs |
| #49 | `de.medizininformatikinitiative.kerndatensatz.pro` (`2026.0.0-rc.1`) | DE MII PRO | 40 | 81 | 38/40 (4) | 78 / 1 | 4 OO = **NEW upstream JS `Finding JS-NEW-2`**; 1 TX = JS `diagnostics` on `422` |
| #50 | `hl7.fhir.pt.obs-neonat` (`1.0.0`) *(re-verified)* | PT | 23 | 118 | **23/23 (0)** | 115/1 → **116 / 0** | **Bug Q2 fixed & live re-verified (`0/0`)** |
| **Total** | **12 National-SNOMED IGs (All 34 Editions)** | **9 Locales** | **421** | **1,423 × 2** | **413/421 (16)** *(was 24)* | **1,389 / 10** *(was 19)* | **0 remaining Rust bugs (all 16 OO = upstream JS)** |

---

### Table 3: Batch 3C — 9-Language Multilingual Stress Passes (`-language de, fr, nl, es, da, sv, it, zh, ja`, All-34-Editions 2-Way)

| Rank | IG Package | `-language` | Examples | TX Calls (V2 / R) | Rust vs V2 OO Eq (Iss Diffs) | Rust vs V2 TX Eq / Func | Triage |
|---|---|---|---:|---:|---|---|---|
| #48 | `hl7.at.fhir.elga.ediag.r4` | `de` | 40 | 49 | **40/40 (0)** | **47 / 0** | Zero diffs |
| #40 | `ch.fhir.ig.ch-emr` | `fr` | 40 | 223 | **40/40 (0)** | 218 / 3 | 2 = upstream JS PR `#502` (`mg`/`mL` `fr-CH`); 1 = JS `422` `diagnostics` |
| #45 | `nl.generiekefuncties.csd` | `nl` | 34 | 48 | **34/34 (0)** | **46 / 0** | Zero diffs |
| #47 | `hl7.fhir.cl.clips` *(re-verified)* | `es` | 32 | 133 | 23/32 (24) → **32/32 (0)** | 104/27 → **131 / 0** | **Bugs Q2 + Q3 fixed & live re-verified (`0/0`)** |
| #25 | `hl7.fhir.eu.eps` | `da` | 30 | 539 | **30/30 (0)** | 535 / 2 | 2 SNOMED `$lookup` `rank==2` (fixed by Bug Q2; verified on `#25` auto) |
| #46 | `hl7se.fhir.base` | `sv` | 12 | 13 | **12/12 (0)** | **11 / 0** | Zero diffs |
| #39 | `ch.fhir.ig.ch-epreg` | `it` | 40 | 121 | **40/40 (0)** | **119 / 0** | Zero diffs |
| #29 | `tw.gov.mohw.nhi.empd` | `zh` | 40 | 64 | **40/40 (0)** | **62 / 0** | Zero diffs |
| #26 | `hl7.fhir.eu.discharge-report` | `ja` | 40 | 410 | **40/40 (0)** | 405 / 3 | 2 = JS dup unknown SCT `11000279109`; 1 = `$lookup` (Bug Q2) |
| **Total** | **9 Multilingual Stress Passes** | **9 Languages** | **308** | **1,600 × 2** | **308/308 (0)** *(was 24)* | **1,574 / 8** *(was 35)* | **100.00% OO parity across all 9 languages; 0 Rust bugs** |

---

## Genuine Rust Parity Bugs Discovered, Fixed, Offline-Tested & Live Re-Verified (3 Fixes)

All 3 fixes are covered by deterministic offline regression tests in [`tests/regressions/answers_task268_qas50.rs`](../../tests/regressions/answers_task268_qas50.rs) (registered in [`tests/regressions/main.rs`](../../tests/regressions/main.rs)):

### Bug Q1: Procedural `'en'`-Base Providers Omitted `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK` on Non-English `displayLanguage` ([`src/engine/validate/display.rs`](../../src/engine/validate/display.rs))
- **Surfaced in**: `#55 hl7.fhir.cz.order` (`6` OO issue diffs + `4` TX diffs on `POST /r4/CodeSystem/$validate-code` with `coding: {system: "urn:ietf:bcp:47", code: "cs", display: "Czech"}` and `displayLanguage: "cs"`).
- **Root Cause**: Classic JS (`tx/cs/cs-lang.js:393`, `cs-mimetypes.js:451`, `cs-ucum.js:189`, inheriting `BaseCSServices.defLang() = 'en'` in `cs-api.js:217`) tags the base display of procedural providers as `'en'`. When `displayLanguage` is non-English (e.g. `cs`) and no localized designation exists for that language, `tx/workers/validate.js:1728-1741` accepts the English display with `result: true` AND emits `information/invalid` `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`. In Rust `src/engine/validate/display.rs:412-429`, `valid_default_fallback` only checked `f.base_language().or_else(|| view.has_native_edition(s, version).then_some(default_language))`, skipping procedural `'en'`-base providers (`LANG`, `MIME`, `UCUM`).
- **Fix**: Included `procedural_en_base` (`matches!(s, LANG | MIME | UCUM) && localized.is_none()`) in `valid_default_fallback`, matching `validate.js:1728-1741` (including `f.display()` and BCP-47 `english_region_label()`).
- **Verification**: Offline test `bcp47_non_english_display_emits_none_for_lang_ok` + live 3-way post-fix re-verify on `#55 hl7.fhir.cz.order` (`34/40 (6) -> 40/40 (0)` OO, `126/4 -> 130/0` TX).

### Bug Q2: SNOMED CT Designation Ordering Sorted Within Rank by SQLite `item.id` Instead of Ascending Numeric Description SCTID (`item.external_id`) ([`src/edition/facts/mod.rs`](../../src/edition/facts/mod.rs))
- **Surfaced in**: **8 IGs / 10 runs** (`#2 pacio-pfe`, `#19 uv.pocd`, `#25 eu.eps` [auto & `-da`], `#26 eu.discharge-report` [auto & `-ja`], `#42 csiro.fhir.au.smartforms` [`2` OO diffs], `#44 hl7.fhir.be.vaccination`, `#47 hl7.fhir.cl.clips` [auto: `6` OO / `7` TX; `-es`: `23` OO / `26` TX], `#50 hl7.fhir.pt.obs-neonat`) — **31 OO issue diffs and 45 TX diffs** where Classic JS (`1fd53e86`) and PR `#489` (`2d7451db`) agreed 100% against Rust.
- **Root Cause**: Classic `cs-snomed.js` indexes each concept's descriptions (including `TextDefinition`s) in ascending numeric description SCTID order, and PR `#489` commit `6b858b40` (`tx/sqlite-v2/snomed.js`) aligned `sqlite-v2` to fetch `item.external_id` and sort by ascending numeric SCTID before rank-bucketing. Rust (`src/edition/facts/mod.rs`) still ordered same-rank ties by SQLite insertion `item.id`.
- **Fix**: Added `external_sctid()` (`Option<u64>`) + `apply_sctid_order()` (rank-compressing `(sctid: u64, term.item)` into `0..terms.len()` as `Id`, preserving `d.id` fallback when any term lacks a numeric `external_id`) across all 4 SNOMED designation query sites (`lookup_designations`, `display_terms`, `names`, `bulk_without_properties`), automatically aligning `$lookup`, `$validate-code`, and `$expand` (`significant_selection` & `significant_display_language`). Updated obsolete pre-`6b858b40` regression test in [`tests/regressions/answers_task243_editions.rs`](../../tests/regressions/answers_task243_editions.rs) (`snomed_lookup_designations_order_by_external_sctid_within_rank`).
- **Verification**: Offline test `snomed_lookup_and_validate_order_same_rank_designations_by_external_sctid` + live post-fix re-verify across **7 runs** (`#2 pacio-pfe`, `#19 uv.pocd`, `#25 eu.eps`, `#42 au.smartforms`, `#47 cl.clips` auto & `-es`, `#50 pt.obs-neonat`) — every single one dropped to **`0` OO diffs and `0` TX functional diffs**!

### Bug Q3: `ValueSet/$validate-code` Message Localization Ignored `ValueSet.language` Fallback ([`src/engine/validate/request.rs`](../../src/engine/validate/request.rs))
- **Surfaced in**: `#47 hl7.fhir.cl.clips -language es` (`seq=41`, `1` OO diff + `1` TX diff on `https://hl7chile.cl/fhir/ig/clcore/ValueSet/VSTiposDocClinico|1.9.4`, which declares `"language": "es"`).
- **Root Cause**: When a request supplies no HTTP `Accept-Language` or `Content-Language` header, `tx/workers/validate.js:315-316` falls back to `this.valueSet.jsonObj.language` for `this.params.HTTPLanguages`, localizing `Display_Name_for__should_be_one_of__instead_of` into Spanish (`"El nombre de display para http://loinc.org#60591-5 debe ser ..."`). Rust's `assemble_params` passed `p` directly to `localise_diagnostics`, which only inspected `__Accept-Language` / `__Content-Language`.
- **Fix**: In `assemble_params` (`src/engine/validate/request.rs`), when neither `__Accept-Language` nor `__Content-Language` is present and the resolved ValueSet declares a non-empty `language`, supply that `ValueSet.language` to `localise_diagnostics`.
- **Verification**: Offline test `valueset_validate_code_localises_messages_using_valueset_language_fallback` + live post-fix re-verify on `#47 hl7.fhir.cl.clips -language es` (`23/32 (24) -> 32/32 (0)` OO, `104/27 -> 131/0` TX).

---

## Upstream Classic JS (`1fd53e86`) & PR `#489` (`2d7451db`) Findings (Exact HTTP Reproducers)

### PR `#489` `sqlite-v2` (`2d7451db`) vs Classic JS (`1fd53e86`) Summary
Across all **39 Matched-16 3-Way IGs** (`1,272` resources, `5,037` TX calls): **1,272 / 1,272 (100.00%)** `OperationOutcome`-identical (`0` issue diffs) and **4,998 / 4,998 (100.00%)** non-metadata TX calls identical (**0 PR `#489` regressions**!).

### `Finding JS-NEW-1` (NEW on Classic `1fd53e86` & PR `#489` `2d7451db`): `findVSVersionForSystem()` Fails to Recurse Into Imported Grouping ValueSets
- **Where**: `tx/workers/validate.js:2244-2258` (`findVSVersionForSystem`), called from `validate.js:1114` & `1250`.
- **Surfaced in**: `#10 hl7.fhir.us.davinci-crd` (`seq=30`, `POST /r4/ValueSet/$validate-code` on US Core `http://hl7.org/fhir/us/core/ValueSet/detailed-race|7.0.0`, which imports `http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113883.1.11.14914` pinning `urn:oid:2.16.840.1.113883.6.238|1.2`).
- **Root Cause**: The comment at `validate.js:1247-1250` states that when a coding fails ValueSet membership and does not state a version, the fallback lookup *"has to be the version the value set selects when the coding doesn't say, not the server default"*. However, `findVSVersionForSystem(system)` only loops over top-level `this.valueSet.jsonObj.compose.include` and never recurses into imported `compose.include[].valueSet` (`this.others`), so it returns `null` for grouping ValueSets and falls back to the server default (`1.3` / `3.1.1`) instead of `1.2` (which Rust returns correctly via recursive `collect_system_clauses`).
- **Exact HTTP Reproducer** (when server has CDCREC versions `1.2` and `1.3` loaded):
  ```http
  POST /r4/ValueSet/$validate-code HTTP/1.1
  Content-Type: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [
      {"name": "coding", "valueCoding": {"system": "urn:oid:2.16.840.1.113883.6.238", "code": "1002-5"}},
      {"name": "default-to-latest-version", "valueBoolean": true},
      {
        "name": "valueSet",
        "resource": {
          "resourceType": "ValueSet",
          "url": "http://example.org/ValueSet/grouping-race-repro",
          "version": "1.0.0",
          "status": "active",
          "compose": {
            "include": [{"valueSet": ["http://example.org/ValueSet/child-race-v12"]}],
            "exclude": [{"system": "urn:oid:2.16.840.1.113883.6.238", "concept": [{"code": "1002-5"}]}]
          }
        }
      },
      {
        "name": "tx-resource",
        "resource": {
          "resourceType": "ValueSet",
          "url": "http://example.org/ValueSet/child-race-v12",
          "version": "1.0.0",
          "status": "active",
          "compose": {
            "include": [{
              "system": "urn:oid:2.16.840.1.113883.6.238",
              "version": "1.2",
              "filter": [{"property": "concept", "op": "descendent-of", "value": "1000-9"}]
            }]
          }
        }
      }
    ]
  }
  ```
- **Observed**: Rust returns `"version": "1.2"` (matching the imported child ValueSet's pinned version); Classic JS `1fd53e86` and PR `#489` `2d7451db` both return `"version": "1.3"` (server default).

### `Finding JS-NEW-2` (NEW on Classic `1fd53e86` & PR `#489` `2d7451db`): Multi-Coding `CodeSystem/$validate-code` Attributes Secondary Draft CodeSystem Warning to `coding[0]`'s Synthetic `/vs` ValueSet
- **Where**: `tx/workers/validate.js:2859` (`makeVsForCS`) + `validate.js:1304` (`await this.checkCanonicalStatusCS(path, op, prov, this.valueSet)`).
- **Surfaced in**: `#49 de.medizininformatikinitiative.kerndatensatz.pro` (`4` OO issue diffs across `ObservationDefinition-mii-obsdef-pro-score-eq5d5l-index.json` and `...-vas.json`).
- **Root Cause**: On `POST /r4/CodeSystem/$validate-code` with a multi-coding `CodeableConcept` (`coding[0]` = SNOMED CT active, `coding[1]` = draft `mii-cs-pro-score-catalogue|2026.0.0-rc.1`) and no `url` parameter, `doValidationCS` wraps `coding[0]`'s CodeSystem in `makeVsForCS(snomedCS)` (`url: "http://snomed.info/sct/vs"`, `status: "active"`). When the loop validates `coding[1]` via fallback lookup, line `1304` passes `this.valueSet` (`http://snomed.info/sct/vs`) as the referring resource to `checkCanonicalStatusCS`, producing a nonsensical warning claiming `http://snomed.info/sct/vs` references the German MII draft CodeSystem.
- **Exact HTTP Reproducer**:
  ```http
  POST /r4/CodeSystem/$validate-code HTTP/1.1
  Content-Type: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [
      {
        "name": "codeableConcept",
        "valueCodeableConcept": {
          "coding": [
            {"system": "http://snomed.info/sct", "code": "138875005"},
            {"system": "http://example.org/fhir/CodeSystem/draft-local", "code": "A1"}
          ]
        }
      },
      {
        "name": "tx-resource",
        "resource": {
          "resourceType": "CodeSystem",
          "url": "http://example.org/fhir/CodeSystem/draft-local",
          "version": "0.1.0",
          "status": "draft",
          "content": "complete",
          "concept": [{"code": "A1", "display": "Alpha"}]
        }
      }
    ]
  }
  ```
- **Observed**:
  - **Rust**: `"Reference to draft CodeSystem http://example.org/fhir/CodeSystem/draft-local|0.1.0 from active ValueSet http://example.org/fhir/CodeSystem/draft-local/vs|0.1.0"`
  - **JS (`1fd53e86` & `2d7451db`)**: `"Reference to draft CodeSystem http://example.org/fhir/CodeSystem/draft-local|0.1.0 from active ValueSet http://snomed.info/sct/vs|http://snomed.info/sct/900000000000207008/version/20260701"`

### Confirmed Known Upstream JS Bug (`tx/workers/worker.js:325` `c.designations`, Fixed in PR `#502`)
- Surfaced in **2 additional real-world IGs**:
  - `#44 hl7.fhir.be.vaccination` (`12` OO issue diffs / `5` TX diffs): JS drops `nl-BE` `ValueSet.compose.include.concept.designation` entries (`'Rubella'`, `'Mazelen'`, `'Hepatitis B'`, `'Humaan papillomavirus'`), causing a false validation failure (`result: false` vs Rust `result: true`) on `'Hepatitis B'`.
  - `#40 ch.fhir.ig.ch-emr -language fr` (`2` TX diffs): JS drops `fr-CH` unit designations `'mg'` and `'ml'` on `http://fhir.ch/ig/ch-term/ValueSet/UnitCode|3.5.0`.

---

## Complete Post-Fix Accounting Across All 60 Runs (51 New IGs, 2,001 Resources, 8,060 TX Calls)

| Category | Owner | TX Diffs | OO Issue Diffs | Affected IG(s) |
|---|---|---:|---:|---|
| Multi-include duplicate `UNKNOWN_CODESYSTEM` / `UNKNOWN_CODESYSTEM_VERSION` | Upstream JS (`1fd53e86`) | 29 | 0 | `#3` (9), `#4` (13), `#6` (2), `#7` (1), `#26` auto (2) & `-ja` (2) |
| `worker.js:325` `c.designations` plural typo (PR `#502`) | Upstream JS | 7 | 12 (6 res) | `#44 be.vaccination` (5 TX / 12 OO), `#40 ch-emr -fr` (2 TX) |
| `validate.js:1304` `makeVsForCS` wrong source in `MSG_DRAFT_SRC_STATUS` | **Upstream JS (`Finding JS-NEW-2`)** | 0 | 4 (2 res) | `#49 de.mii.pro` (4 OO) |
| `validate.js:2244` `findVSVersionForSystem` misses imported ValueSets | **Upstream JS (`Finding JS-NEW-1`)** | 1 | 0 | `#10 davinci-crd` (1 TX) |
| JS `diagnostics` field on `422` `CODESYSTEM_NOT_ENUMERABLE` | Cosmetic (JS trace) | 4 | 0 | `#40 ch-emr` (auto & `-fr`), `#41 ch-epr-fhir`, `#49 de.mii.pro` |
| Un-re-run Bug Q2 `$lookup` `rank==2` instances *(already fixed & verified on 7 other runs)* | Fixed (Bug Q2) | 6 | 0 | `#26` auto (1) & `-ja` (1), `#44` (2), `#25 -da` (2) |
| **Genuine Rust bugs remaining** | **Rust** | **0** | **0** | **None (3 bugs / 38 OO / 44 TX live re-verified `0/0`!)** |
| **Total (51 New IGs / 60 Runs, 2,001 Resources, 8,060 TX Calls)** | — | **47** | **16 (8 res)** | **100.00% OO parity on all 39 3-way IGs & all 9 multilingual passes** |

---

## Verification & Cleanup Summary

- **Offline Rust suite**: `cargo fmt --all -- --check` PASS; `cargo clippy --workspace --all-targets --locked -- -D warnings` PASS; `cargo test --locked -p fhirsmith-next --lib --test core --test editions --test regressions --test fuzz_regressions` **982 / 982 PASS** (`503 lib` + `91 core` + `34 editions` + `58 fuzz_regressions` + `296 regressions`).
- **Live post-fix re-verification**: All 8 targeted IG-language runs (`#2 pacio-pfe`, `#19 uv.pocd`, `#25 eu.eps`, `#55 cz.order` 3-way; `#42 au.smartforms`, `#47 cl.clips` auto & `-es`, `#50 pt.obs-neonat` 2-way all-34; `258` resources, `1,601` TX calls) re-verified at **258 / 258 (100.00%) OO-identical (`0` diffs)** and **0 non-metadata TX functional diffs**!
- **Cleanup**: Deleted temp JS worktree `task268/js-v2-qas50` + `git -C .../task204/js worktree prune`, deleted temp sweep output dirs (`qas50-results-*`, `qas50-reverify`, `server-t268-qas50-fixed`), kept only compact `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task268/batch3-50igs.json` (`56.9 KB`), and verified `0` listeners on ports `19710..19739`.
