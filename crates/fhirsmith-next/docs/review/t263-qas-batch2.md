# Task 263 Track 3: Batch 2 Real-World `build.fhir.org/ig/qas.json` IG Sweep Report (21 New IGs)

## Executive Summary

Using the unified `tools/ig_3way_sweep.py` + `tools/tx_harness/` harness (`validator_cli.jar` v7.0.6, `-ecosystem n/a`, `-show-message-ids`, fresh isolated `-txCache` per server/IG, `hgvs_validation_url: null` aligned offline across all servers), we scouted `https://build.fhir.org/ig/qas.json` excluding all 34 previously swept IGs (`us-core-8`, `ips-2`, `mcode-4`, `genomics-3`, `ipa-1`, `fhir-ipa`, `fhir-ips`, `davinci-ecdx`, `fhir-mCODE-ig`, and all 25 IGs from Task 260's `selected-igs.json`) and swept **21 brand-new real-world HL7 Implementation Guides** (**17 FHIR R4 + 4 FHIR R5**; all 9 FHIR R3 `3.0.2` entries in `qas.json` are branches of `hl7.fhir.nl.zorgviewer`, already swept in Tasks 260–261) across untouched domains: WHO SMART Guidelines (ANC, DDCC), US Vital Records (BFDR, VRDR), Da Vinci (RA, PDex, PAS), CPG / BSeR / CQF Measures, German Medication (`de.fhir.medication`), Austrian Core R5 (`hl7.at.fhir.core.r5`), EU Laboratory (`hl7.fhir.eu.laboratory`), Pharmaceutical Quality R5, Order Catalog R5, Australian eRequesting (`hl7.fhir.au.ereq`), Swiss CH IDMP R5 / CH ELM / CH EMED, Belgian Lab (`hl7.fhir.be.lab`), and Swedish Medical Alert Information (`hl7se.fhir.r4.ig.medicalalertinformation`).

Across the **21 primary IG runs** (**1,531 validated clinical/example resources**, **2,842 live TX HTTP calls per server**) plus **6 multilingual stress runs** (`-language de`, `-language fr`, `-language sv`: **454 resources**, **849 TX calls per server**) — **27 total IG-language runs, 1,985 validated resources, 3,691 TX calls per server**:

1. **15-IG 3-Way Matched-16 Sweep (`Classic JS origin/main 280b0906` Oracle vs `PR #489 sqlite-v2 JS eb98d1dc` vs `Rust server-t262b` baseline → post-fix)**:
   - **1,223 resources, 2,139 TX calls per server**, `unmatched = +0/-0` on every IG.
   - **13 / 15 IGs achieved 100.00% zero-diff 3-way parity** (`0` OO issue diffs AND `0` non-metadata TX functional diffs across all 3 servers) on baseline — including all 3 R5 IGs (`hl7.fhir.uv.pharm-quality`, `hl7.fhir.uv.order-catalog`, `hl7.at.fhir.core.r5`), `who.ddcc`, `hl7.fhir.us.vrdr`, `hl7.fhir.us.davinci-ra`, `hl7.fhir.us.davinci-pdex`, `hl7.fhir.us.davinci-pas`, `hl7.fhir.uv.cpg`, `hl7.fhir.us.bser`, `hl7.fhir.us.cqfmeasures`, `de.fhir.medication`, and `hl7.fhir.eu.laboratory`.
   - **1 genuine Rust validation bug** was surfaced in `#1 smart.who.int.anc` (`Immunization-flu-immunization-example.json`, 1 OO diff + 1 TX diff): on `CodeSystem/$validate-code` with a multi-coding `CodeableConcept`, Rust emitted an extra informational `provider_reason` issue (`"Not a valid expression: ..."`) for a secondary (`other_system`) SNOMED coding (`1.181E+12`), whereas Classic JS (`tx/workers/validate.js:1305-1335`) suppresses `ctxt.message` on secondary non-named CodeSystem lookups.
   - Fixed surgically in [`src/engine/validate/inspect.rs`](../../src/engine/validate/inspect.rs) (`!other_system`), covered by 2 offline deterministic regression tests in [`tests/regressions/answers_task263_qas_batch2.rs`](../../tests/regressions/answers_task263_qas_batch2.rs) (wired into [`tests/regressions/main.rs`](../../tests/regressions/main.rs)), and **live 3-way post-fix re-verified on `#1 smart.who.int.anc`**, bringing all **15 / 15 3-way IGs to 1,223 / 1,223 (100.00%) `OperationOutcome`-identical (`0` issue diffs)**.
   - **PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS `origin/main` (`280b0906`)**: **1,223 / 1,223 (100.00%)** `OperationOutcome`-identical (`0` issue diffs), **2,139 / 2,139** exact 1:1 request parity, and **0 semantic regressions**. The only 2 non-metadata TX diffs across 2,139 calls are cosmetic SNOMED `$lookup` `rank == 2` designation ordering (`#1 smart.who.int.anc` `#77386006`, `#3 hl7.fhir.us.bfdr` `#54134001`, already fixed in `fork/sqlite-v2-format-round2` `6b858b40`).

2. **6-IG Tier-2 All-34-Editions National-SNOMED 2-Way Sweep (`Rust` vs `PR #489 sqlite-v2 JS`, AU/CH/BE/SE SNOMED loaded)**:
   - **308 / 308 (100.00%)** resources `OperationOutcome`-identical (`0` issue diffs) and **691 / 691 (100.00%)** non-metadata TX calls identical (`0` functional diffs across all 6 IGs: `#16 ch.fhir.ig.ch-idmp` [R5 CH], `#17 hl7.fhir.au.ereq` [AU], `#18 ch.fhir.ig.ch-elm` [CH], `#19 ch.fhir.ig.ch-emed` [CH], `#20 hl7.fhir.be.lab` [BE], `#21 hl7se.fhir.r4.ig.medicalalertinformation` [SE]).

3. **6 Multilingual Stress Runs (`-language de`, `-language fr`, `-language sv` — 454 resources, 849 TX calls)**:
   - **0 Rust bugs**. All **17 / 17** non-metadata TX diffs (`10` OO issue diffs) are upstream FHIRsmith JS bugs where Rust is spec-correct:
     - **Brand-new upstream Classic JS (`280b0906`) & PR `#489` JS bug (`Finding JS-NEW-1`)**: `tx/workers/validate.js:876-900` passes the same `displays` accumulator into both `checkConceptSet` (`include.system`) and `checker.check` (`include.valueSet`) on an intersection `compose.include` (`http://hl7.eu/fhir/laboratory/ValueSet/lab-orderCodes-eu-lab|0.1.1`), duplicating every valid display choice (`'X' (de-DE) or 'X' (de-DE)` / `'X' (fr-FR) or 'X' (fr-FR)`) in `#18 ch.fhir.ig.ch-elm` (`-de` and `-fr`, 2 TX diffs / 6 OO diffs). The same outer-`displays` pass-through also exists on `compose.exclude` at `tx/workers/validate.js:938`.
     - **Confirmed `tx/workers/worker.js:325` `c.designations` plural typo (`Finding JS-2`, fixed in PR `#502`)**: surfaced in 2 additional real-world IGs — `#11 de.fhir.medication -de` (`8` TX diffs: drops German `de-DE` UCUM unit designations `'Tag(e)'`, `'Stunde(n)'`, `'Woche(n)'`) and `#19 ch.fhir.ig.ch-emed -fr` (`7` TX diffs / `4` OO diffs: drops `fr-CH` unit & substance designations `'mg'`, `'ml'`, `'g'`, `'cm'`, `'nitroglycérine' (fr-CH)`).

4. **Test-Suite `/tmp` tmpfs RAM-Leak Fix**:
   - Replaced all 3 `static OnceLock<(tempfile::TempDir, ...)>` fixtures (`tests/regressions/answers_task154.rs`, `tests/regressions/answers_task159.rs`, `tests/editions/path_switches.rs`) with a shared concurrency-safe on-disk fixture cache (`cached_edition()` / `cached_editions(10)` in [`tests/common/synthetic_snomed.rs`](../../tests/common/synthetic_snomed.rs)) under `<CARGO_TARGET_DIR>/test-fixtures/synthetic-snomed-v1/`, eliminating ~208 MB/run of leaked `/tmp` tmpfs files across `cargo test` invocations.

---

## Selection Notes & Alignment Setup

- **Catalog**: Compact metadata saved at `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task263/batch2-igs.json` (54 KB).
- **R3 Note**: Every FHIR R3 (`3.0.2`) entry currently listed in `build.fhir.org/ig/qas.json` (9 entries) is a branch of `hl7.fhir.nl.zorgviewer`, already swept in Tasks 260–261.
- **Dependency Substitution**: Initial R5 candidate `#15 lt.hl7.fhir.lab` failed `validator_cli.jar` IG loading due to an unpublished private base IG dependency; it was replaced cleanly by R5 `#15 hl7.at.fhir.core.r5` (HL7 Austria Core R5, German-language R5 national core IG).
- **Servers**:
  - **Classic JS Oracle**: `origin/main` @ `280b0906` (includes PR `#492`), `snomed.load = "mmap"` over v21 `.cache`, matched 16 editions (`classic-oracle-setup.md`).
  - **PR `#489` `sqlite-v2` JS**: `task204/js` (`eb98d1dc`), unified `sqlite-v2:` over `editions-r4dev-final/*.db` (`matched16` for 3-way, `all` 34 editions for Tier-2 & multilingual).
  - **Rust**: Baseline `server-t262b` (`c3a6cef`), then post-fix release build from `task263-qas-batch2`.
- **Ports**: Strictly `19700..19729`. Example cap: `--max-examples 120` (stratified by terminology system & `resourceType`). Disk stayed `>= 90.0 GiB` free throughout.

---

## Per-IG Results Tables

### Table 1: 3-Way Matched-16 Sweep (15 New IGs: 12 R4 + 3 R5 — Classic JS `280b0906` vs PR `#489` `sqlite-v2` JS vs Rust)

| Rank | IG Package (`version`) | FHIR | Examples | TX Calls (C / V2 / R) | Rust vs Classic OO Equal (Iss Diffs) | Rust vs Classic TX Eq / Func | PR #489 V2 vs Classic OO Equal (Iss Diffs) | PR #489 V2 vs Classic TX Eq / Func |
|---|---|---|---:|---|---:|---|---:|---|
| #1 | `smart.who.int.anc` (`0.3.0`) *(baseline)* | 4.0.1 | 120 | 197 / 197 / 197 | 119/120 (1) | 190 / 5 | **120/120 (0)** | 195 / 1 |
| #1 | `smart.who.int.anc` (`0.3.0`) ***(post-fix)*** | 4.0.1 | 120 | 197 / 197 / 197 | **120/120 (0)** | 191 / 4* | **120/120 (0)** | 195 / 1† |
| #2 | `who.ddcc` (`1.0.0`) | 4.0.1 | 57 | 49 / 49 / 49 | **57/57 (0)** | **47 / 0** | **57/57 (0)** | **48 / 0** |
| #3 | `hl7.fhir.us.bfdr` (`2.0.0`) | 4.0.1 | 120 | 553 / 553 / 553 | **120/120 (0)** | 550 / 1† | **120/120 (0)** | 551 / 1† |
| #4 | `hl7.fhir.us.vrdr` (`3.0.0`) | 4.0.1 | 97 | 239 / 239 / 239 | **97/97 (0)** | **237 / 0** | **97/97 (0)** | **238 / 0** |
| #5 | `hl7.fhir.us.davinci-ra` (`3.0.0`) | 4.0.1 | 86 | 131 / 131 / 131 | **86/86 (0)** | **129 / 0** | **86/86 (0)** | **130 / 0** |
| #6 | `hl7.fhir.us.davinci-pdex` (`2.2.1`) | 4.0.1 | 79 | 40 / 40 / 40 | **79/79 (0)** | **38 / 0** | **79/79 (0)** | **39 / 0** |
| #7 | `hl7.fhir.us.davinci-pas` (`2.2.1`) | 4.0.1 | 47 | 112 / 112 / 112 | **47/47 (0)** | **110 / 0** | **47/47 (0)** | **111 / 0** |
| #8 | `hl7.fhir.uv.cpg` (`3.0.0-ballot`) | 4.0.1 | 120 | 103 / 103 / 103 | **120/120 (0)** | **101 / 0** | **120/120 (0)** | **102 / 0** |
| #9 | `hl7.fhir.us.bser` (`2.0.0-ballot`) | 4.0.1 | 79 | 172 / 172 / 172 | **79/79 (0)** | **170 / 0** | **79/79 (0)** | **171 / 0** |
| #10 | `hl7.fhir.us.cqfmeasures` (`5.0.0`) | 4.0.1 | 25 | 44 / 44 / 44 | **25/25 (0)** | **42 / 0** | **25/25 (0)** | **43 / 0** |
| #11 | `de.fhir.medication` (`2.0.0-ballot`) | 4.0.1 | 120 | 21 / 21 / 21 | **120/120 (0)** | **19 / 0** | **120/120 (0)** | **20 / 0** |
| #12 | `hl7.fhir.eu.laboratory` (`2.2.0-ci`) | 4.0.1 | 46 | 228 / 228 / 228 | **46/46 (0)** | **226 / 0** | **46/46 (0)** | **227 / 0** |
| #13 | `hl7.fhir.uv.pharm-quality` (`1.0.0`) | 5.0.0 | 120 | 83 / 83 / 83 | **120/120 (0)** | **81 / 0** | **120/120 (0)** | **82 / 0** |
| #14 | `hl7.fhir.uv.order-catalog` (`1.0.0`) | 5.0.0 | 70 | 134 / 134 / 134 | **70/70 (0)** | **132 / 0** | **70/70 (0)** | **133 / 0** |
| #15 | `hl7.at.fhir.core.r5` (`2.1.0`) | 5.0.0 | 37 | 33 / 33 / 33 | **37/37 (0)** | **31 / 0** | **37/37 (0)** | **32 / 0** |
| **Total (post-fix)** | **15 Matched-16 IGs (12 R4 + 3 R5)** | **4/5** | **1,223** | **2,139 / 2,139 / 2,139** | **1,223/1,223 (0)** | **2,104 / 5** | **1,223/1,223 (0)** | **2,122 / 2** |

*(Metadata-only counts: Rust vs Classic `30` [`2 × 15`]; V2 vs Classic `15` [`1 × 15`]; Rust vs V2 `30` [`2 × 15`]. `unmatched = +0/-0` on every IG. Post-fix Rust vs V2 totals: `1,223/1,223` OO equal [`0` diffs], `2,106` equal TX / `3` `MSG_DRAFT_SRC_STATUS` ordering diffs.)*
*\* `#1 smart.who.int.anc` post-fix: `3` `MSG_DRAFT_SRC_STATUS` informational issue-ordering diffs (`0` OO diffs) + `1` SNOMED `$lookup` `#77386006` `rank == 2` designation order diff vs Classic (`0` diffs vs V2 on that call).*
*† Cosmetic SNOMED `$lookup` `rank == 2` designation order (`#77386006` in `#1 anc`, `#54134001` in `#3 bfdr`; Rust and PR `#489` `sqlite-v2` agree 100%, identical designation sets).*

### Table 2: Tier-2 All-34-Editions National-SNOMED 2-Way Sweep (6 New IGs: 1 R5 + 5 R4 — Rust vs PR `#489` `sqlite-v2` JS)

| Rank | IG Package (`version`) | FHIR | SNOMED Edition Loaded | Examples | TX Calls (V2 / R) | Rust vs V2 OO Equal (Iss Diffs) | Rust vs V2 TX Eq / Func |
|---|---|---|---|---:|---|---:|---|
| #16 | `ch.fhir.ig.ch-idmp` (`1.0.0-ballot`) | 5.0.0 | CH `2011000195101` | 46 | 56 / 56 | **46/46 (0)** | **54 / 0** |
| #17 | `hl7.fhir.au.ereq` (`1.0.1-ci-build`) | 4.0.1 | AU `32506021000036107` | 48 | 56 / 56 | **48/48 (0)** | **54 / 0** |
| #18 | `ch.fhir.ig.ch-elm` (`1.16.0`) | 4.0.1 | CH `2011000195101` | 120 | 237 / 237 | **120/120 (0)** | **235 / 0** |
| #19 | `ch.fhir.ig.ch-emed` (`6.0.1`) | 4.0.1 | CH `2011000195101` | 60 | 96 / 96 | **60/60 (0)** | **94 / 0** |
| #20 | `hl7.fhir.be.lab` (`1.0.1`) | 4.0.1 | BE `11000172109` | 22 | 243 / 243 | **22/22 (0)** | **241 / 0** |
| #21 | `hl7se.fhir.r4.ig.medicalalertinformation` (`0.1.0`) | 4.0.1 | SE `45991000052106` | 12 | 15 / 15 | **12/12 (0)** | **13 / 0** |
| **Total** | **6 National-SNOMED IGs (1 R5 + 5 R4)** | **4/5** | **All 34 Editions** | **308** | **703 / 703** | **308/308 (0)** | **691 / 0** |

### Table 3: Multilingual Stress Passes (`-language de`, `-language fr`, `-language sv` — All 34 Editions, Rust vs PR `#489` `sqlite-v2` JS)

| Rank | IG Package | Language | Examples | TX Calls (V2 / R) | Rust vs V2 OO Equal (Iss Diffs) | Rust vs V2 TX Eq / Func | Root Cause |
|---|---|---|---:|---|---:|---|---|
| #11 | `de.fhir.medication` | `de` | 120 | 21 / 21 | **120/120 (0)** | 11 / 8 | Upstream JS `worker.js:325` `c.designations` (PR `#502`) |
| #18 | `ch.fhir.ig.ch-elm` | `de` | 120 | 237 / 237 | 117/120 (3) | 234 / 1 | **NEW Upstream JS** `validate.js:876-900` (`Finding JS-NEW-1`) |
| #18 | `ch.fhir.ig.ch-elm` | `fr` | 120 | 237 / 237 | 117/120 (3) | 234 / 1 | **NEW Upstream JS** `validate.js:876-900` (`Finding JS-NEW-1`) |
| #19 | `ch.fhir.ig.ch-emed` | `fr` | 60 | 96 / 96 | 59/60 (4) | 87 / 7 | Upstream JS `worker.js:325` `c.designations` (PR `#502`) |
| #20 | `hl7.fhir.be.lab` | `fr` | 22 | 243 / 243 | **22/22 (0)** | **241 / 0** | Zero diffs |
| #21 | `hl7se.fhir.r4.ig.medicalalertinformation` | `sv` | 12 | 15 / 15 | **12/12 (0)** | **13 / 0** | Zero diffs |
| **Total** | **6 Multilingual Runs** | **de/fr/sv** | **454** | **849 / 849** | **447/454 (10)** | **820 / 17** | **0 Rust bugs (17/17 upstream JS)** |

---

## Genuine Rust Bug Discovered, Fixed, Tested & Live Re-Verified

### Fix 1: Suppress `provider_reason` & Emit `Unknown_Code_in_Version` on Secondary (`other_system`) Codings in `CodeSystem/$validate-code`
- **Surfaced in**: `#1 smart.who.int.anc` (`Immunization-flu-immunization-example.json`, 1 OO diff + 1 TX diff): `POST /r4/CodeSystem/$validate-code` on a 5-coding `CodeableConcept` whose `coding[0]` resolves `http://smart.who.int/anc/CodeSystem/anc-custom-codes#ANC.B10.DE195` and whose `coding[3]` is `http://snomed.info/sct#1.181E+12` (an Excel-formatted SNOMED code).
- **Symptom**: Classic JS `280b0906` and PR `#489` `sqlite-v2` JS both emitted only the `error/code-invalid` `Unknown_Code_in_Version` issue for `coding[3]`, whereas Rust additionally emitted an `information/code-invalid` issue: `"Not a valid expression: Found content (\".\") after end of expression at character 2"`.
- **Root Cause**: `tx/workers/validate.js` wraps only the primary named CodeSystem in `makeVsForCS(codeSystem)` (`validate.js:2859-2901`). Secondary codings from other CodeSystems (`other_system`) do not match `makeVsForCS`, so they fall into `checkCodeableConcept`'s secondary lookup (`validate.js:1305-1335`), where emitting `ctxt.message` (`provider_reason`) is commented out (`validate.js:1308-1315`) and `Unknown_Code_in_Version` is emitted unconditionally (`validate.js:1327`). In Rust [`src/engine/validate/inspect.rs:906`](../../src/engine/validate/inspect.rs), `if node.is_none_or(|n| all_snomed(n) || whole(n))` evaluated to `true` for *every* coding on `CodeSystem/$validate-code`, forgetting to exclude `other_system` (already computed at line 410).
- **Fix**: Guarded line 906 with `if !other_system && node.is_none_or(|n| all_snomed(n) || whole(n))`, keeping `provider_reason` intact on direct primary `CodeSystem/$validate-code` while suppressing it (and setting `checked.unknown_in_version = true`) on secondary `other_system` codings.
- **Tests**: Added 2 deterministic offline tests in [`tests/regressions/answers_task263_qas_batch2.rs`](../../tests/regressions/answers_task263_qas_batch2.rs) (wired into [`tests/regressions/main.rs`](../../tests/regressions/main.rs)):
  1. `cs_validate_code_other_system_suppresses_snomed_provider_reason` (verifies suppression on `other_system` AND retention on direct primary `CodeSystem/$validate-code`).
  2. `cs_validate_code_other_system_versionless_uses_unknown_code_in_version` (verifies `Unknown_Code_in_Version` on versionless secondary CodeSystems).
- **Live Re-Verification**: Post-fix 3-way run on `#1 smart.who.int.anc` eliminated the OO diff (`119/120 -> 120/120`, `0` issue diffs) and TX diff (`190 -> 191` equal vs Classic, `191 -> 192` equal vs SQLiteV2).

---

## Upstream Classic JS (`280b0906`) & PR `#489` `sqlite-v2` JS Findings (Exact HTTP Reproducers)

### Finding JS-NEW-1 (NEW, Unfixed on `origin/main` `280b0906`): Intersection `compose.include` (`system` + `valueSet`) Duplicates Every Valid Display Choice
- **Affected**: `#18 ch.fhir.ig.ch-elm` (`-language de` and `-language fr`, 1 TX diff + 3 OO issue diffs each on `Bundle-ChlamydiaPatientMissingBirthdate.json`, `Bundle-ChlamydiaPatientMissingNameGiven.json`, `Bundle-ChlamydiaPatientPartialBirthdate.json`). Affects **both** Classic JS `origin/main` (`280b0906`) and PR `#489` `sqlite-v2` JS.
- **Root Cause**: In `tx/workers/validate.js:876-900`, when a `ValueSet.compose.include` clause specifies **both** `cc.system` (with a filter, e.g. `ORDER_OBS = Both`) **and** `cc.valueSet` (an imported ValueSet intersection):
  ```js
  // tx/workers/validate.js:876
  if ((system === '%%null%%' || cs.system() === system) &&
      await this.checkConceptSet(path, 'in', cs, cc, code, displays, ...)) {
    result = true;
  }
  // tx/workers/validate.js:889-901
  for (let u of cc.valueSet || []) {
    ...
    if (result === true) {
      // BUG: passes the SAME `displays` accumulator already populated by checkConceptSet above!
      result = await checker.check(path, system, version, code, displays, ...);
    }
  }
  ```
  Both `checkConceptSet` and `checker.check` call `listDisplaysFromCodeSystem(displays, cs, loc)` for the exact same code (`http://loinc.org#16600-9`), and `Designations.addDesignation` does not deduplicate. (A sister bug exists at `tx/workers/validate.js:938` in `compose.exclude`, where line 924 isolates `excludeDisplays` for `cc.system`, but line 938 passes outer `displays` instead of `excludeDisplays` into `checker.check` for `cc.valueSet`!)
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
          "url": "http://example.org/ValueSet/intersection-dup-repro",
          "version": "1.0.0",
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
          "version": "1.0.0",
          "status": "active",
          "compose": {
            "include": [{
              "system": "http://loinc.org",
              "concept": [{"code": "16600-9"}]
            }]
          }
        }
      },
      {
        "name": "coding",
        "valueCoding": {
          "system": "http://loinc.org",
          "code": "16600-9",
          "display": "Chlamydia trachomatis rRNA [Presence] in Genital specimen by Probe"
        }
      },
      {"name": "displayLanguage", "valueCode": "de"},
      {"name": "lenient-display-validation", "valueBoolean": true}
    ]
  }
  ```
- **Observed**:
  - **Rust (spec-correct)**: `"Valid display is 'Chlamydia trachomatis rRNA [Nachweis] in Probenmaterial vom Genitaltrakt mittels Sondendetektion' (de-DE) (for the language(s) 'de')"`
  - **Classic JS `280b0906` & PR `#489` JS (buggy)**: `"Valid display is one of 2 choices: 'Chlamydia trachomatis rRNA [Nachweis] in Probenmaterial vom Genitaltrakt mittels Sondendetektion' (de-DE) or 'Chlamydia trachomatis rRNA [Nachweis] in Probenmaterial vom Genitaltrakt mittels Sondendetektion' (de-DE) (for the language(s) 'de')"` (exact same string repeated twice!).

### Finding JS-2: `tx/workers/worker.js:325` `c.designations` Plural Typo (Confirmed Across 2 More Real-World IGs; Fixed in PR `#502`)
- **Affected**:
  - `#11 de.fhir.medication` (`-language de`, 8 TX diffs, 0 OO diffs): `DosageUnitsOfTimeDgMP`, `PeriodUnitsOfTimeDgMP`, `MindestabstandUnitsOfTimeDgMP` (`http://unitsofmeasure.org` `#d`/`#h`/`#wk`/`#mo` with `designation: [{"language": "de-DE", "value": "Tag(e)"}]` etc.). Rust returns `'Tag(e)'`/`'Stunde(n)'`/`'Woche(n)'`; unpatched JS drops them and falls back to `'d'`/`'h'`/`'wk'`.
  - `#19 ch.fhir.ig.ch-emed` (`-language fr`, 7 TX diffs, 4 OO diffs): `UnitCode|3.5.0` (`#mg`/`#mL`/`#g`/`#cm` → Rust returns `fr-CH` `'mg'`/`'ml'`/`'g'`/`'cm'`, JS falls back to `'milligram'`/`'milliliter'`/`'gram'`/`'centimeter'`) and `ActivePharmaceuticalIngredient|3.5.0` (SNOMED `#387404004`, where JS omits `'nitroglycérine' (fr-CH)` from the valid display choices).
- **Exact HTTP Reproducer (`de.fhir.medication`)**:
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
          "url": "http://ig.fhir.de/igs/medication/ValueSet/DosageUnitsOfTimeDgMP",
          "version": "2.0.0-ballot",
          "status": "active",
          "compose": {
            "include": [{
              "system": "http://unitsofmeasure.org",
              "concept": [{
                "code": "d",
                "designation": [{"language": "de-DE", "value": "Tag(e)"}]
              }]
            }]
          }
        }
      },
      {"name": "inferSystem", "valueBoolean": true},
      {"name": "code", "valueCode": "d"},
      {"name": "displayLanguage", "valueCode": "de"}
    ]
  }
  ```

### Finding V2-1: PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS `origin/main` (`280b0906`)
- Across all **15 3-way IGs / 1,223 resources / 2,139 TX calls**: **1,223 / 1,223 (100.00%)** `OperationOutcome`-identical (`0` issue diffs), **0 semantic regressions**.
- The only **2 / 2,139** non-metadata TX diffs are cosmetic SNOMED `$lookup` `rank == 2` designation order diffs (`#1 smart.who.int.anc` `#77386006`, `#3 hl7.fhir.us.bfdr` `#54134001` — identical designation sets `13/13` and `9/9`, Rust and `sqlite-v2` agree 100%, fixed in `fork/sqlite-v2-format-round2` `6b858b40`).

---

## Complete Accounting of Remaining Post-Fix Non-Metadata TX Diffs (`22` Across 3,691 Calls)

| Category | Owner | TX Diffs | OO Issue Diffs | Affected IG(s) |
|---|---|---:|---:|---|
| `validate.js:876-900` intersection `include.system` + `include.valueSet` display duplication | **Upstream JS (`280b0906`, NEW)** | 2 | 6 (6 res) | `#18 ch-elm` (`-de`: 1, `-fr`: 1) |
| `worker.js:325` `c.designations` plural typo | Upstream JS (PR `#502`) | 15 | 4 (1 res) | `#11 de.fhir.medication -de` (8), `#19 ch-emed -fr` (7) |
| `MSG_DRAFT_SRC_STATUS` informational issue ordering | Cosmetic | 3 | 0 | `#1 smart.who.int.anc` |
| SNOMED `$lookup` `rank == 2` designation order (Classic `.cache` vs SQLiteV2/Rust) | Cosmetic (PR `#489` `6b858b40`) | 2 | 0 | `#1 smart.who.int.anc` (1), `#3 us.bfdr` (1) |
| **Genuine Rust bugs remaining** | **Rust** | **0** | **0** | **None (1 TX / 1 OO fixed!)** |
| **Total (27 Runs, 1,985 Resources, 3,691 TX Calls)** | — | **22** | **10 (7 res)** | **100.00% OO parity across all 21 primary IGs** |

---

## Verification & Reproducibility

```bash
# 1. 3-way matched-16 sweep (15 IGs: 12 R4 + 3 R5)
python3 tools/ig_3way_sweep.py \
  --selected-igs /home/jmandel/hobby/.agent-scratch/fhirsmith-next/task263/batch2-igs.json \
  --rust-bin /path/to/fhirsmith-next \
  --classic-js /path/to/js-classic-280b0906 \
  --sqlite-v2-js /path/to/js-sqlite-v2 \
  --port-min 19700 --port-max 19729 \
  --edition-set matched16 \
  --ranks 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 \
  --max-examples 120 \
  --results-dir /path/to/results-3way

# 2. Tier-2 all-34-editions 2-way sweep (6 national-SNOMED IGs: AU/CH/BE/SE)
python3 tools/ig_3way_sweep.py \
  --selected-igs /home/jmandel/hobby/.agent-scratch/fhirsmith-next/task263/batch2-igs.json \
  --rust-bin /path/to/fhirsmith-next \
  --sqlite-v2-js /path/to/js-sqlite-v2 \
  --port-min 19700 --port-max 19729 \
  --edition-set all \
  --ranks 16 17 18 19 20 21 \
  --max-examples 120 \
  --results-dir /path/to/results-tier2
```

Rust checks run under `flock -o /home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task263/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings)
- `cargo test --locked --test regressions --test editions --lib`: PASS (0 failed; `answers_task263_qas_batch2`: 2/2 PASS; synthetic SNOMED fixtures cached cleanly in `target-shared/test-fixtures/synthetic-snomed-v1/`, 0 `/tmp` leaks)
