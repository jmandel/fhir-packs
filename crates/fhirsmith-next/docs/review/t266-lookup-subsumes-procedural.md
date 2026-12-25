# Task 266 Track 2A: Deep 3-Way `$lookup`, `$subsumes` & Procedural Code Systems Adversarial Audit

Measured on **2026-12-08** across **FHIR STU3 (`/r3`), R4 (`/r4`), and R5 (`/r5`)** against three live terminology servers on the matched 16-edition matrix (`editions-r4dev-final/*.db` vs Classic `.cache`/SQLite counterparts), plus an extra **all-34-editions** 2-way pass covering national SNOMED CT editions (`AU`, `BE`, `CH`, `DK`, `ES`, `SE`, `IPS`):

1. **Oracle**: Classic JS `HealthIntersections/FHIRsmith` `origin/main` @ **`280b0906`** (post-PR `#492`)
2. **Candidate 1**: PR `#489` `sqlite-v2` JS `fork/sqlite-v2-format-round2` @ **`2d7451db`**
3. **Candidate 2**: Rust `fhirsmith-next` — baseline **`server-t265`** (`eda28955`), then rebuilt & live re-verified after fixes as **`server-t266-lp`** (branch `task266-lookup-proc`)

---

## Executive Summary

- **Total live adversarial coverage**: **1,564 test cases** (**4,664 live HTTP requests** across all 3 servers, JSON + XML `Accept: application/fhir+xml` & XML POST bodies, `GET` + `POST Parameters`):
  - **Part 1 — `$lookup`**: **426** 3-way cases across R3/R4/R5 (SNOMED CT simple + SCG + inactive + Intl/US/UK/NL versions, LOINC regular/parts/answers/multilingual/supplements, RxNorm, ICD-11 MMS + post-coordination + Foundation + ICF, CPT base + modifier expressions, NDC, UNII, OMOP, ICD-10-CM, THO/Core, inline `tx-resource` CodeSystems + supplements, `GET` vs `POST`, JSON vs XML, error/edge cases) + **14** national SNOMED 2-way cases.
  - **Part 1 — `$subsumes`**: **202** 3-way cases across R3/R4/R5 (SNOMED CT simple/deep/inactive/SCG/versions, LOINC hierarchy, ICD-11 MMS/Foundation/ICF + valid & invalid post-coordination, RxNorm, inline `tx-resource` `is-a`/`grouped-by`/`part-of`/`classified-with`/fragment/diamond/cycles, `codeA`/`codeB` vs `codingA`/`codingB`, `GET` vs `POST`, JSON vs XML, error/edge cases) + **14** national SNOMED 2-way cases.
  - **Part 2 — Procedural & Internal Code Systems**: **908** 3-way cases across R3/R4/R5 sweeping every procedural & built-in code system (`urn:ietf:bcp:47` + `AllLanguages`/`Languages`, `http://unitsofmeasure.org` + `ucum-common`, `urn:ietf:bcp:13` MIME, `urn:iso:std:iso:3166`, `urn:iso:std:iso:4217`, `https://www.usps.com/`, `http://unstats.un.org/unsd/methods/m49/m49.htm`, `urn:ietf:rfc:3986`, `http://hl7.org/fhir/sid/icf`) across `$validate-code`, `$lookup`, `$expand`, and `$subsumes`, including supplements, filters, `activeOnly`, `displayLanguage`, case sensitivity, malformed/boundary inputs, and XML.
- **Rust Bugs Uncovered & Fixed**: **8** genuine Rust parity bugs uncovered across the 1,536 live 3-way cases:
  - **7 fixed on `task266-lookup-proc`** (3 in `src/engine/lookup.rs`, 3 in `src/engine/subsumes.rs`, 1 in `src/procedural.rs`), backed by **7 deterministic offline regression tests** in [`tests/regressions/answers_task266_lookup_proc.rs`](../../tests/regressions/answers_task266_lookup_proc.rs) and live re-verified across all 1,536 cases.
  - **1 documented for Stage 1 integration (`R8`)** in `src/engine/expand/mod.rs:2622` (exclusively owned by `t266-sync-492`; exact 3-line patch & HTTP reproducer in Section 3 below).
- **PR `#489` `2d7451db` Verdict**: **0 regressions** vs Classic JS `280b0906` across all **1,536** live 3-way cases (**100.0% semantic parity**: `1,530/1,536` strict exact, `3` known LOINC `LA6111-4` `ORDER_ONLY`, `3` `0ms`/`1ms` `diagnostics` timing jitter on `CODESYSTEM_NOT_ENUMERABLE`).
- **Upstream Classic JS `280b0906` Verdict**: **0 new bugs** surfaced across these 1,536 cases (note: `280b0906` already fixes pre-`#492` `lookup.js` `coding` `nullOk=true` + `txp.supplements` and `cs-cs.js` `91019b30` displayless parent/child empty `description`).

---

## 1. Per-Surface 3-Way Parity Matrix (Before vs After Rust Fixes)

### (a) Matched 16-Edition 3-Way Sweep (`1,536` cases across R3, R4, R5)

| Surface | Cases | Pair | Pre-Fix (`server-t265`) | Post-Fix (`server-t266-lp`) | Remaining Non-Exact Triage |
|---|---:|---|---|---|---|
| **`$lookup`** | 426* | Rust vs Classic `280b0906` | `411` exact, `3` order, `8` semantic, `2` status *(424 pre-fix)* | **`421` exact, `3` order, `0` semantic, `2` status** | `3` known V2-vs-Classic `LA6111-4` param order (`Rust == V2` exact); `2` test-manifest `id_override="x-ndc"` (`CodeSystem/x-ndc/$lookup`) |
| **`$lookup`** | 426 | Rust vs PR `#489` `2d7451db` | `414` exact, `8` semantic, `2` status *(424 pre-fix)* | **`424` exact, `0` semantic, `2` status** | `2` test-manifest `id_override="x-ndc"` only (**100.0%** exact on all 424 aligned cases) |
| **`$lookup`** | 426 | PR `#489` vs Classic `280b0906` | `423` exact, `3` order | **`423` exact, `3` order** | `3` known LOINC `LA6111-4` AnswerList parameter order (`ORDER_ONLY`) |
| **`$subsumes`** | 202 | Rust vs Classic `280b0906` | `191` exact, `11` status | **`202 / 202 (100.0%) EXACT`** | **0** |
| **`$subsumes`** | 202 | Rust vs PR `#489` `2d7451db` | `191` exact, `11` status | **`202 / 202 (100.0%) EXACT`** | **0** |
| **`$subsumes`** | 202 | PR `#489` vs Classic `280b0906` | `202 / 202 (100.0%) EXACT` | **`202 / 202 (100.0%) EXACT`** | **0** |
| **`procedural`** | 908 | Rust vs Classic `280b0906` | `892` exact, `6` semantic, `10` status | **`901` exact, `5` semantic, `2` status** | `5` JS `diagnostics` ms-trace on 422 `CODESYSTEM_NOT_ENUMERABLE` (MIME & URI); `2` Bug R8 (`expand/mod.rs:2622`, see Section 3) |
| **`procedural`** | 908 | Rust vs PR `#489` `2d7451db` | `892` exact, `6` semantic, `10` status | **`901` exact, `5` semantic, `2` status** | Same `5` timing-trace `diagnostics` + `2` Bug R8 |
| **`procedural`** | 908 | PR `#489` vs Classic `280b0906` | `904` exact, `4` semantic | **`905` exact, `3` semantic** | `3` `0ms` vs `1ms` timing jitter inside `diagnostics` on `CODESYSTEM_NOT_ENUMERABLE` |
| **Total 3-Way** | **1,536** | **Rust vs Classic `280b0906`** | `1,494` exact (`97.4%`) | **`1,524` exact (`99.22%`), `3` order (`99.41%`)** | **0** genuine Rust bugs remaining in owned modules; **1** follow-up (`R8`, 2 cases) in `expand/mod.rs` |

*\*2 cases (`w2-lookup-{r4,r5}-icd11_source_details`) were added during re-verification to confirm native ICD-11 `source.details` stayed 3-way EXACT after Fix R3 (`1,534 -> 1,536` cases).*

### (b) Per-Procedural-System Breakdown (Post-Fix `server-t266-lp` vs Classic `280b0906`)

| Procedural / Built-In System | URI | Cases (R3/R4/R5) | Exact | Non-Exact Breakdown |
|---|---|---:|---:|---|
| **BCP-47 & `AllLanguages`/`Languages`** | `urn:ietf:bcp:47` | 290 | 288 | `2` Bug R8 (`filter="United"` on filtered BCP-47 `$expand`, `expand/mod.rs:2622`) |
| **UCUM & `ucum-common`** | `http://unitsofmeasure.org` | 242 | **242 (100%)** | `0` |
| **MIME Types** | `urn:ietf:bcp:13` | 111 | 109 | `2` JS timing-trace `diagnostics` on 422 `CODESYSTEM_NOT_ENUMERABLE` (R4/R5) |
| **ISO-3166 (incl. subdivisions & retired)** | `urn:iso:std:iso:3166` | 77 | **77 (100%)** | `0` |
| **ISO-4217 (incl. retired currencies)** | `urn:iso:std:iso:4217` | 55 | **55 (100%)** | `0` |
| **USPS States & Territories** | `https://www.usps.com/` | 38 | **38 (100%)** | `0` |
| **UN M49 Regions & Hierarchy** | `http://unstats.un.org/unsd/methods/m49/m49.htm` | 28 | **28 (100%)** | `0` |
| **RFC 3986 URI** | `urn:ietf:rfc:3986` | 41 | 38 | `3` JS timing-trace `diagnostics` on 422 `CODESYSTEM_NOT_ENUMERABLE` (R3/R4/R5) |
| **ICF 2001a (incl. qualifiers)** | `http://hl7.org/fhir/sid/icf` | 21 | **21 (100%)** | `0` |
| **XML Wire Probes (`Accept: application/fhir+xml`)** | BCP-47 / UCUM / USPS | 9 | **9 (100%)** | `0` |
| **Total Procedural** | — | **908** | **901** | `5` timing-only `diagnostics` + `2` Bug R8 (`expand/mod.rs`) |

*(Note: 4 `proc_xml` cases overlap system counts above; exact unique case total is `908`.)*

### (c) All-34-Editions National SNOMED CT 2-Way Sweep (`28` cases, Rust vs PR `#489` `2d7451db`)

Tested `AU` (`en`), `BE` (`fr`), `CH` (`de`), `DK` (`da`), `ES` (`es`), `SE` (`sv`), and `IPS` (`en`) across R4 and R5 (`$lookup` with national `displayLanguage` + `$subsumes`):
- **`$subsumes`**: **14 / 14 (100.0%) EXACT**.
- **`$lookup`**: **10 / 14 EXACT**, **4 / 14 `ORDER_ONLY`** (`CH` & `ES` multilingual designation tie-breaking between `fr`/`de`/`es` items of identical rank — identical designation set, `0` semantic diffs).

---

## 2. Genuine Rust Bugs Fixed on `task266-lookup-proc` (7 Fixes)

| ID | File | Cases Fixed | Root Cause & Fix | Offline Regression Test |
|---|---|---:|---|---|
| **R1** | `src/engine/lookup.rs:843` | 3 (R3/R4/R5) | **PR `#492` `91019b30` / ISS-11**: `$lookup` on CodeSystem resources emitted `{"name":"description","valueString":""}` on derived `child` / hierarchy `parent` when the relative had no `display`. Fixed to omit `description` when `label.is_empty()` (matching `tx/cs/cs-cs.js:1165-1184`). Updated 2 pre-`#492` pinned assertions in `answers_task242_ecl_validate.rs` and `answers_task243_core.rs`. | `lookup_omits_empty_description_on_displayless_parent_and_child` |
| **R2** | `src/engine/lookup.rs:148-162` | 3 (R3/R4/R5) | `$lookup` with `coding` on an unknown system/version returned `422 UNKNOWN_CODESYSTEM_EXP` (`"A definition for CodeSystem '...' could not be found, so the value set cannot be expanded"`), whereas Classic `280b0906` (`tx/workers/lookup.js:111-138`) and PR `#489` pass `nullOk=true` for both `coding` and `system`+`code` and return `422 not-found` `"CodeSystem not found: <system>[ version <v>]"`. Removed the obsolete `if by_coding.is_some()` branch. | `lookup_coding_unknown_system_matches_system_code_error` |
| **R3** | `src/engine/lookup.rs:339-348` | 2 (R4/R5) | `$lookup` with `property=<prop>.details` expanded `Coding` properties on arbitrary inline `CodeSystem` resources, whereas Classic JS (`tx/cs/cs-icd11.js:663-665`) and PR `#489` (`tx/sqlite-v2/properties.js:50`) restrict `.details` to native edition mapping properties (e.g. ICD-11 `source.details`). Gated `details` extraction on `view.uses_native_edition(s, version)`. Live-verified ICD-11 `source.details` remains 3-way EXACT. | `lookup_dot_details_ignored_on_codesystem_resources` |
| **R4** | `src/engine/subsumes.rs:89-111` | 8 (R3) | **R3 BCP-47 `$subsumes` broken (422 vs 200)**: `SubsumesNeedsComplete` (`UPSTREAM-BUG-005`) only exempted `has_native_edition()`, forgetting built-in procedural/internal providers (`urn:ietf:bcp:47`, UCUM, MIME, URI, ISO-3166, ISO-4217, USPS, M49). Because `hl7.terminology.r3#6.2.0` ships a `not-present` CodeSystem stub for `urn:ietf:bcp:47`, every R3 BCP-47 `$subsumes` call failed with `422 UNKNOWN_CODESYSTEM_EXP`. Exempted built-in providers (matching JS `worker.js:195-202`). | `subsumes_bcp47_not_blocked_by_not_present_codesystem_stub` |
| **R5** | `src/engine/subsumes.rs:174-189` | 9 (R3/R4/R5) | **ICD-11 post-coordination `$subsumes` status mismatch (404 vs 400)**: `view.probe_codes` skips invalid ICD-11 post-coordinated expressions (e.g. `1A00&XN6P4`), causing `$subsumes` to emit `404 Unknown_Code_in_Version` instead of propagating the typed `400 code-invalid` `ICD11_PC_VALUE_NOT_ON_AXIS` error. When `edition_config(s, &version).is_some_and(|c| c.postcoordination)` and a code misses `probe_codes`, `resolve` now calls `view.fact_once(s, v, codes[i])?` in `codeA`-then-`codeB` order before falling back to `404`. | `subsumes_icd11_invalid_postcoordination_propagates_400_pc_error` |
| **R6** | `src/engine/subsumes.rs:75-78` | 2 (R4/R5) | `$subsumes` enforced `check-system-version` (returning `422 conflict`), whereas `tx/workers/subsumes.js:123,131` passes `checkVer = false` to `findCodeSystem` (matching `lookup.js`). Applied `let view = &view.without_version_checks();` in `subsumes::run` (identical to `lookup.rs:84`). | `subsumes_ignores_check_system_version_like_js_subsumes_worker` |
| **R7** | `src/procedural.rs:1530-1540` | 1 (R3) | Whole-system BCP-47 `$expand` (`ValueSet/all-languages`) when THO `Languages` ValueSet is absent (as in R3) returned `422 not-supported` `"Install the THO Languages ValueSet for whole-system enumeration"`, whereas Classic JS (`tx/cs/cs-lang.js:690`) and PR `#489` return `422 not-found` (`unknown`, `VS_EXP_IMPORT_UNK`): `"Unable to find included value set 'http://terminology.hl7.org/ValueSet/Languages'"`. Aligned to exact JS error. | `expand_bcp47_whole_system_missing_languages_vs_matches_js_import_error` |

---

## 3. Follow-Up Rust Bug Outside Owned Files (`R8`, `src/engine/expand/mod.rs`)

Per `@coordinator` (#275), `src/engine/expand/mod.rs` is owned by `t266-sync-492` during Track 1/2A. Documented here with exact reproducer and 3-line patch for Stage 1 integration:

- **Bug R8 — Filtered BCP-47 `$expand` with text `filter=...` returns HTTP 200 instead of 422 `TEXT_SEARCH_NOT_SUPPORTED`** (`2` cases: `w2-procedural-{r4,r5}-w2_bcp47_exp-lang_en_text_flt`):
  - **Reproducer** (R4 & R5):
    ```http
    POST /r4/ValueSet/$expand
    Content-Type: application/fhir+json

    {
      "resourceType": "Parameters",
      "parameter": [
        {
          "name": "valueSet",
          "resource": {
            "resourceType": "ValueSet",
            "url": "http://example.org/t266/w2-bcp-en",
            "status": "active",
            "compose": {
              "include": [{
                "system": "urn:ietf:bcp:47",
                "filter": [{"property": "language", "op": "=", "value": "en"}]
              }]
            }
          }
        },
        {"name": "filter", "valueString": "United"},
        {"name": "count", "valueInteger": 10}
      ]
    }
    ```
  - **Observed**: Rust returns HTTP `200` with 6 matching `en-*` tags; both Classic JS `280b0906` (`tx/cs/cs-api.js:1015`, `cs-lang.js` does not override `searchFilter`) and PR `#489` `2d7451db` return HTTP `422` `not-supported` (`TEXT_SEARCH_NOT_SUPPORTED`: `"Text search is not supported for the code system 'urn:ietf:bcp:47'"`).
  - **Root cause & 3-line patch (`src/engine/expand/mod.rs:2622-2629`)**: `unsearchable` only checks `uses_native_edition(system)` + `cfg.reading.search.is_none()`, omitting procedural systems without `searchFilter` (`crate::procedural::LANG` when `!c.filters.is_empty()` / `c.concepts.is_empty() && c.imports.is_empty()`, and similarly `UCUM` when filtered rather than `ucum-common`):
    ```rust
    let no_search = (node.view.uses_native_edition(system, &c.version)
        && node.view.edition_config(system, &c.version)
            .is_some_and(|cfg| cfg.reading.search.is_none()))
        || (system == crate::procedural::LANG && c.has_filters());
    (no_search && c.concepts.is_empty() && c.imports.is_empty()).then_some(system)
    ```

---

## 4. PR `#489` (`2d7451db`) & Upstream Classic JS (`280b0906`) Findings

- **PR `#489` `sqlite-v2` (`2d7451db`) vs Classic JS (`280b0906`)**: **0 regressions** across all 1,536 live 3-way cases:
  - `$lookup`: `423/426` strict exact + `3/426` known LOINC `LA6111-4` AnswerList property ordering (`ORDER_ONLY`; matches Rust identically).
  - `$subsumes`: `202/202` (**100.0% strict exact**) including valid & invalid ICD-11 post-coordination (`1A00&XN62R`, `1A00&XN6P4`, `2C25.0&XK8G`), SNOMED SCG expressions, LOINC, RxNorm, and inline DAGs/cycles.
  - Procedural systems: `905/908` strict exact + `3/908` benign `0ms`/`1ms` timestamp jitter inside `OperationOutcome.issue[0].diagnostics` on `CODESYSTEM_NOT_ENUMERABLE`.
- **Upstream Classic JS (`280b0906`)**: **0 new bugs** surfaced across this 1,536-case corpus. Confirmed that `280b0906` already incorporates PR `#492` fixes for `$lookup` displayless parent/child (`91019b30`) and `coding` `$lookup` `nullOk=true` + `txp.supplements` (`tx/workers/lookup.js:111-138`).

---

## 5. Verification Gates

- `cargo fmt --all -- --check`: **PASS**
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: **PASS** (0 warnings)
- `cargo test --locked -p fhirsmith-next --lib --test core --test regressions`: **PASS** (`496` lib + `91` core + `283` regressions = `870` passed, `0` failed, `106` edition-pinned ignored)
- Live 3-way re-verification (`server-t266-lp` vs Classic `280b0906` vs PR `#489` `2d7451db`, `1,536` cases across R3/R4/R5): **PASS** (`$subsumes` `202/202` 100% exact; `$lookup` `424/424` aligned cases 100% exact vs V2; procedural `901/908` exact with `0` remaining bugs in owned files).
