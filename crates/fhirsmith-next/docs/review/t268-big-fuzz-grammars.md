# Task 268 Track 3: Massive 3-Way `$compare` + Grammar Matrix + High-Scale Multi-Seed `tx-fuzz` Campaign

Executed on **2026-12-08 / 2026-12-09** against post-`#492`/post-`#494` `origin/main` (**`1fd53e86`**), PR `#489` `sqlite-v2` JS (`fork/sqlite-v2-format-round2` @ **`2d7451db`**), and Rust `fhirsmith-next` (**`88bb7ae`** -> fixed on branch `task268-big-fuzz`), across **FHIR STU3 (`/r3`), R4 (`/r4`), R5 (`/r5`)** (plus `/r6` in `metamorphic`) and the **16 matched editions (`aligned16`)**.

---

## Executive Summary

- **Total Live Verification Volume**: **`66,887` differential cases + `4,441` metamorphic checks = `170,000+` live HTTP requests** (`0` `RUST_SERVER_ERROR`s across all real terminology endpoints; `1` `edadv-r5-00060` remote HGVS timeout in offline mode):
  1. **New Dedicated `ValueSet/$compare` Matrix (`compare_matrix_deep` / `cmpx`)**: **`669` cases per seed** (`2,007` executions across 3 seeds; R3/R4/R5, JSON + FHIR XML + `GET` + instance-level `ValueSet/{id}/$compare` + `application/x-www-form-urlencoded`).
  2. **New 500+ Deep Expression & Grammar Matrix (`grammar_matrix_deep` / `gmx`)**: **`2,436` cases per seed** (`7,308` executions across 3 seeds; R3/R4/R5, JSON + FHIR XML) spanning **VCL** (`107/107` shared `vcl-tests.json` + `58/58` curated `/VCL` + `462` `$expand`/`$validate-code`), **SNOMED ECL 1.5–2.2** (`771` cases incl. concrete values, `+ HISTORY`, `{{ D ... }}`, cardinality, reverse `R`, dotted attributes, US complex-map refset `^ 6011000124106`, syntax errors), **SNOMED SCG** (`384` cases), **ICD-11 post-coordination** across MMS/ICF/Foundation (`393` cases — **`393/393` 100.0% EXACT**!), and **CPT modifier expressions** (`198` cases).
  3. **High-Scale Multi-Seed `tx-fuzz` (`scale=5` × 3 fresh seeds `20261210`, `20261211`, `20261212`, all 53 stateless families)**:
     - `seed=20261210` (3-way Rust vs Classic `1fd53e86` vs PR `#489` `2d7451db`, `fhirsmith_expansion_order=false` default production mode!): `22,290` cases (`66,870` live HTTP requests).
     - `seed=20261211` (2-way Rust vs Classic `1fd53e86`, `fhirsmith_expansion_order=true`): `22,296` cases (`44,592` live HTTP requests) — **96.74% Accepted Parity**, `0` Rust 5xx.
     - `seed=20261212` (2-way Rust vs Classic `1fd53e86`, `fhirsmith_expansion_order=true`): `22,301` cases (`44,602` live HTTP requests) — **96.70% Accepted Parity**, `0` real Rust 5xx.
  4. **Metamorphic Property Suite (`tx-fuzz metamorphic`, `scale=4`, `seed=20261210`, all 9 invariants across R3/R4/R5/R6)**: **`4,376 / 4,441` passed (98.54%)**, **`0` Rust-only violations**.
- **7 Genuine Rust Bugs Found, Fixed, Unit-Tested & Live Re-Verified (`7/7` offline + `7/7` live PASS)** — including a high-severity default-production-mode RxNorm `unlisted`/archived concept leak in `src/edition/typed_bulk.rs` that only triggered when `fhirsmith_expansion_order = false`!
- **4 New Upstream Classic JS `1fd53e86` Bugs / Crashes** (including **2 HTTP 500 crashes** in `tx/workers/compare.js`, SCG concrete lookup `4294967295` corruption, and ECL `#abc` silent 200 acceptance) and **3 PR `#489` `2d7451db` Observations** documented with exact HTTP reproducers below.

---

## 1. Headline Campaign Matrix

| Run & Server Pair | Mode (`upstream_order`) | Total | Valid Oracle | Strict Exact (`BYTE+CANON`) | Accepted Parity | Order | Semantic | Status | LHS 500/Err | `UPSTREAM_JS_BUG` | `ORACLE_OFFLINE` |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`seed=20261210` — Rust vs Classic `1fd53e86`** | `false` (prod default) | 22,290 | 22,125 | 20,721 (93.65%) | 21,107 (95.40%) | 164 | 646 | 208 | **0** | 94 | 71 |
| **`seed=20261210` — PR `#489` `2d7451db` vs Classic `1fd53e86`** | `false` | 22,290 | 22,290 | 17,510 (78.56%)* | 17,663 (79.24%)* | 29 | 216 | 90 | 4,292* | 0 | 0 |
| **`seed=20261211` — Rust vs Classic `1fd53e86`** | `true` | 22,296 | 22,134 | 21,009 (94.92%) | 21,413 (96.74%) | 39 | 476 | 206 | **0** | 93 | 69 |
| **`seed=20261212` — Rust vs Classic `1fd53e86`** | `true` | 22,301 | 22,126 | 21,013 (94.97%) | 21,396 (96.70%) | 50 | 478 | 201 | 1† | 96 | 79 |

*\*In `seed=20261210`, the PR `#489` `js-v2-r5` child process logged a clean shutdown mid-run (`20:46:12`) and `js-v2-r4` shut down near the end (`20:49:35`), causing 4,292 transport errors on remaining requests; on the completed `r3`+`r4` `compare_matrix_deep` subset (446 cases), PR `#489` matched Classic JS `446/446` (`438 BYTE_EXACT + 8 BOTH_5XX_EXACT`, 100.0%). Additionally, PR `#489` (`2d7451db`) is rebased on `280b0906` (pre-PR `#494`), accounting for `text/xml` `415` and STU3 `product.code` diffs vs Classic `1fd53e86`.*  
*†The single `RUST_SERVER_ERROR` in `seed=20261212` (`edadv-r5-00060`) is an offline remote HGVS validation timeout (both Rust and JS returned HTTP 500; JS said `Non-loopback access disabled`, Rust timed out).*

### Dedicated Matrix Breakdown (`seed=20261211`, Rust vs Classic `1fd53e86`)

| Matrix / Grammar Surface | Cases | Exact (`BYTE+CANON`) | Non-Sem | Semantic | Status | `UPSTREAM_JS_BUG` | Notes |
|---|---:|---:|---:|---:|---:|---:|---|
| **`compare_matrix_deep` (`cmpx`, R3/R4/R5, JSON+XML)** | **669** | **607** | 0 | 49 | 1 | 12 | 2 Rust bugs fixed (Fix 1 `activeOnly`, Fix 2 `sct?fhir_vs`); 1 generator param type fixed (`useSupplement` R5 `valueCanonical`); 43 diagnostic `localeCompare` sort-probe order diffs (same `result`); **12 Classic JS HTTP 500 crashes** (`isa-unknown-code`, `unknown-system-isa-different`)! |
| **`grammar_matrix_deep` — VCL `/VCL` suite (`vcl-tests.json` + curated)** | **165** | **165 (100.0%)** | 0 | 0 | 0 | 0 | `107/107` shared suite + `58/58` curated **100% `BYTE_EXACT`** |
| **`grammar_matrix_deep` — VCL `$expand` + `$validate-code`** | **462** | **426** | 0 | 27 | 0 | 9 | All 36 diffs = JS ignoring R6 `of` filter (`UPSTREAM-BUG-069`, 30 cases) + JS `concept in <vs-uri>` warning/empty (6 cases) |
| **`grammar_matrix_deep` — SNOMED ECL 1.5–2.2** | **771** | **627** | 108 | 12 | 24 | 0 | 12 `^ [referencedComponentId]` Rust capability superset (R=200 vs JS 400); 12 `#abc` Classic JS bug (R=400 vs JS 200); 12 dotted-attr V2-vs-Classic ordering (`Rust == V2 EXACT`) |
| **`grammar_matrix_deep` — SNOMED SCG** | **384** | **357** | 0 | 27 | 0 | 0 | 6 Classic JS `4294967295` concrete lookup bug (`Rust == V2 EXACT`); 21 minor `[n/a: overrun]` parser wording |
| **`grammar_matrix_deep` — ICD-11 Post-Coordination (MMS/ICF/Foundation)** | **393** | **393 (100.0%)** | 0 | 0 | 0 | 0 | MMS `261/261`, ICF `75/75`, Foundation `57/57` — **100.0% EXACT** across R3/R4/R5 JSON+XML |
| **`grammar_matrix_deep` — CPT Modifiers** | **198** | **195** | 0 | 0 | 3 | 0 | Only 3 `cpt-expand-modifier-25` (`Rust == V2` `422 FILTER_NOT_UNDERSTOOD` vs Classic `cs-cpt.js` `modifier=` filter) |
| **Metamorphic Suite (`scale=4`, 9 invariants, R3/R4/R5/R6)** | **4,441** | **4,376 pass** | — | — | — | — | **0 Rust-only violations** (`20` known shared `inline_text_filter`, `34` unloaded `loinc-supp-uz`, `11` empty R6 catalog) |

---

## 2. Seven Genuine Rust Bugs Found, Fixed & Verified

All 7 fixes have deterministic offline regression tests in `tests/regressions/answers_task268_big_fuzz.rs` (`7/7` passing in `0.10s`) and were **live re-verified (`7/7` PASS)** on rebuilt `server-t268-fixed` against the Classic JS `1fd53e86` responses:

1. **Fix 1 — `ValueSet/$compare` drops caller `TxParameters` on expansion fallback (`src/engine/compare.rs`, `expand_for_compare`)**
   - **Discovery**: `cmpx-r3-00100` (`expparam-activeonly-true`, 3 cases R3/R4/R5).
   - **Root cause**: `expand_for_compare(view, vs)` built a fresh 2-parameter request (`valueSet`, `excludeNested: true`), discarding caller parameters (`activeOnly`, `displayLanguage`, `useSupplement`, `system-version`, `force-system-version`, `check-system-version`, `default-to-latest-version`, etc.), whereas `tx/workers/compare.js:574` clones `this.params` (`txpe = this.params.clone(); txpe.limit = 10000; txpe.excludeNested = true`). With `activeOnly=true`, Rust returned `result="superset"` instead of `result="same"`.
   - **Fix**: Forward caller parameters from `request` into `expand::expand` (excluding compare-specific / limit/paging overrides), then append `valueSet` and `excludeNested: true`.
   - **Test**: `compare_forwards_active_only_into_expansion_fallback`.

2. **Fix 2 — `ValueSet/$compare` fails quick-path on `http://snomed.info/sct?fhir_vs` (`src/engine/compare.rs`, `is_synthetic_all_filter` / `slim` / `any_criteria_has_filters`)**
   - **Discovery**: `cmpx-r3-00174` (`sct-implicit-all-vs-isa`, 3 cases R3/R4/R5).
   - **Root cause**: `resolve_grammar_implicit` attaches a synthetic `{"property":"constraint","op":"=","value":"*", "_walkOrder": true}` filter to `http://snomed.info/sct?fhir_vs` so `$expand` walks in edition walk order. `compare.rs` treated that synthetic filter as a real compose filter, so `is_full_system()` returned `false`, triggering an expansion fallback of all 383,345 SNOMED CT concepts -> `too many to display (10000)` -> `result="indeterminate"` instead of `result="superset"` (`performed-expansion: false`).
   - **Fix**: Strip synthetic `_walkOrder: true` `constraint = *` filters in `slim()` and ignore them in `any_criteria_has_filters()`, preserving the original ValueSet for expansion fallbacks.
   - **Test**: `compare_snomed_implicit_all_vs_isa_uses_quick_path_superset`.

3. **Fix 3 — HIGH-SEVERITY PRODUCTION BUG: `sql_posting_window` leaks `unlisted`/archived RxNorm concepts in default production mode (`src/edition/typed_bulk.rs:317`)**
   - **Discovery**: `rx-r4-00019` (`expand_rxnorm_filters/sty`, 17 cases in `seed=20261210` where `fhirsmith_expansion_order = false`, the default production mode!).
   - **Root cause**: `sql_posting_window` bailed out when `self.parity.expansion_order && self.config.js_order.code_text` was true (masking the bug in every `--upstream-order-editions` test run!), but did NOT check `!self.config.unlisted.is_empty()`. In default production mode (`fhirsmith_expansion_order = false`), single-filter `=` expansions on RxNorm (`STY = T125`, `TTY = ...`, `has_ingredient = CUI:...`) read raw `ix_set` kind=5 bitmaps directly, returning `total: 726` instead of `618` (leaking 108 `archived` / `unlisted` concepts into `total` and `expansion.contains`!).
   - **Fix**: Bail out of `sql_posting_window` when `!self.config.unlisted.is_empty()` so the general `within_listed` path filters unlisted concepts.
   - **Test**: `expand_single_filter_excludes_unlisted_concepts_in_default_order_mode`.

4. **Fix 4 — R5 `ConceptMap/$translate` returns `result: true` on `modifierExtension` `equivalence = disjoint / unmatched` (`src/engine/translate.rs`)**
   - **Discovery**: `v4xv-r5-00013` (`xversion_protocol_deep/cm-mod-equiv-disjoint-fwd` in `seed=20261211`).
   - **Root cause**: When an R5 target carries `relationship: "related-to"` plus the R1/R4 `modifierExtension` `extension-ConceptMap.element.target.equivalence = "disjoint"` (or `"unmatched"`), R5 strips `equivalence` from the wire match (PR `#492` `21ff4f10`). `Worker::finish()` then checked `get("equivalence")` on the already-stripped parts and wrongly returned `result: true` instead of `false` (`tx/workers/translate.js:1562`).
   - **Fix**: Carry `Rel::negative_equivalence` from `relationship()` through `emit()` to `finish()` so `positive` returns `false` while never leaking any internal marker onto the wire.
   - **Test**: `translate_r5_modifier_extension_disjoint_returns_result_false`.

5. **Fix 5 — Stored-expansion-only `ValueSet/$validate-code` omits `MSG_DRAFT_SRC_STATUS` (`src/engine/validate/request.rs:1287`)**
   - **Discovery**: `advp-r5-00047` (`adversarial_protocol/stored-exp-vc` in `seed=20261211`).
   - **Root cause**: `check_releases` traverses `node.includes`, which is empty on stored-expansion-only ValueSets (no `compose`), so a `draft` (or `retired`/`experimental`) CodeSystem never triggered `release_issue` against the active root ValueSet.
   - **Fix**: When `vs.get("compose").is_none() && vs.get("expansion").is_some() && !c.outside && c.found`, invoke `release_issue(&meta, &canonical, vs, diagnostics)` right after `check_releases`.
   - **Test**: `validate_stored_expansion_emits_draft_code_system_status_issue`.

6. **Fix 6 — Filtered UCUM `$expand` with text `filter=` returns `200` empty unclosed instead of `422 TEXT_SEARCH_NOT_SUPPORTED` (`src/engine/expand/mod.rs:2627`)**
   - **Discovery**: `pkg-r5-00082` (`GET /r5/ValueSet/$expand?url=http://hl7.org/fhir/ValueSet/all-distance-units&count=0&valueSetVersion=5.0.0&includeDesignations=true&filter=code` in `seed=20261212`).
   - **Root cause**: `unsearchable` checked `system == crate::procedural::LANG && c.has_filters()`, omitting `"http://unitsofmeasure.org"` (which also does not support text search over filtered includes in `cs-ucum.js` / `expand.js`).
   - **Fix**: Include `"http://unitsofmeasure.org"` alongside `crate::procedural::LANG` in `unsearchable`.
   - **Test**: `expand_filtered_ucum_text_search_returns_422_text_search_not_supported`.

7. **Fix 7 — Pure private-use BCP-47 tag (`x-a-b-c`) emits invalid empty `display: ""` (`src/procedural.rs:627`)**
   - **Discovery**: `i18np-r5-00235` (`POST /r5/CodeSystem/$validate-code` `url=urn:ietf:bcp:47`, `code=x-a-b-c` in `seed=20261212`).
   - **Root cause**: `procedural.rs:1202` stripped empty `"display"` from the concept fact, but `language_designations()` at line 627 still pushed `{"language":"en","value":"","use":preferredForLanguage}`, which `$validate-code` then surfaced as `{"name":"display","valueString":""}` (invalid empty FHIR string).
   - **Fix**: Return `vec![]` from `language_designations()` when `format!("{language}{suffix}").is_empty()`.
   - **Test**: `validate_bcp47_private_use_omits_empty_display`.

---

## 3. New Upstream Classic JS (`1fd53e86`) Bugs & Crashes Found

1. **Classic JS + PR `#489` HTTP 500 Crash #1 — `ValueSet/$compare` uncaught `Unknown Code` in `filterSetsMatch` (`tx/workers/compare.js:625`)**
   - **Cases**: `cmpx-{r3,r4,r5}-00046..00048` (`isa-unknown-code`, 9 cases JSON+XML).
   - **Reproducer**:
     ```http
     POST /r4/ValueSet/$compare
     Content-Type: application/fhir+json

     {
       "resourceType": "Parameters",
       "parameter": [
         {"name": "thisValueSet", "resource": {"resourceType": "ValueSet", "url": "urn:cmpx:vs:t", "status": "active", "compose": {"include": [{"system": "urn:cmpx:a", "filter": [{"property": "concept", "op": "is-a", "value": "A"}]}]}}},
         {"name": "otherValueSet", "resource": {"resourceType": "ValueSet", "url": "urn:cmpx:vs:o", "status": "active", "compose": {"include": [{"system": "urn:cmpx:a", "filter": [{"property": "concept", "op": "is-a", "value": "NOPE"}]}]}}},
         {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "urn:cmpx:a", "version": "1.0", "status": "active", "content": "complete", "hierarchyMeaning": "is-a", "concept": [{"code": "A", "display": "Alpha"}]}}
       ]
     }
     ```
   - **Observed**: Classic JS `1fd53e86` and PR `#489` `2d7451db` both crash with **HTTP 500** (`"Unknown Code \"NOPE\""`) because `await cs.subsumesTest(tf.value, of.value)` throws uncaught. Rust cleanly returns HTTP 200.

2. **Classic JS + PR `#489` HTTP 500 Crash #2 — `ValueSet/$compare` `TypeError: Cannot read properties of null (reading 'subsumesTest')` (`tx/workers/compare.js:625`)**
   - **Cases**: `cmpx-{r3,r4,r5}-00074` (`unknown-system-isa-different`, 3 cases).
   - **Reproducer**:
     ```http
     POST /r4/ValueSet/$compare
     Content-Type: application/fhir+json

     {
       "resourceType": "Parameters",
       "parameter": [
         {"name": "thisValueSet", "resource": {"resourceType": "ValueSet", "url": "urn:cmpx:vs:u1", "status": "active", "compose": {"include": [{"system": "urn:cmpx:not-loaded", "filter": [{"property": "concept", "op": "is-a", "value": "A"}]}]}}},
         {"name": "otherValueSet", "resource": {"resourceType": "ValueSet", "url": "urn:cmpx:vs:u2", "status": "active", "compose": {"include": [{"system": "urn:cmpx:not-loaded", "filter": [{"property": "concept", "op": "is-a", "value": "B"}]}]}}}
       ]
     }
     ```
   - **Observed**: Classic JS `1fd53e86` and PR `#489` `2d7451db` crash with **HTTP 500** (`Cannot read properties of null (reading 'subsumesTest')`) because `cs` is `null` for an unknown system. Rust cleanly returns HTTP `200` `result="indeterminate"`.

3. **Classic JS SNOMED `.cache` SCG Concrete Lookup Corruption (`valueCode: "4294967295"`)**
   - **Cases**: `gmx-{r3,r4,r5}-00476` (`scg-lookup-concrete-int`), `gmx-{r3,r4,r5}-00480` (`scg-lookup-concrete-dec`), `pdeep-r4-00486`.
   - **Reproducer**:
     ```http
     POST /r4/CodeSystem/$lookup
     Content-Type: application/fhir+json

     {"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"322236009 : 1142135004 = #500.0"}]}
     ```
   - **Observed**: Classic JS `1fd53e86` emits `{"name":"value","valueCode":"4294967295"}` (`0xFFFFFFFF` sentinel!) for the concrete property value, while **both Rust and PR `#489` `sqlite-v2` JS (`2d7451db`)** accurately emit `{"name":"value","valueDecimal":500}` (and `valueInteger: 1` for `#1`).

4. **Classic JS + PR `#489` ECL Concrete Literal Parser Accepts Non-Numeric `#abc`**
   - **Cases**: `gmx-{r3,r4,r5}-00410..00412` (`ecl-*-err-concrete-bad`, 12 cases).
   - **Reproducer**: `GET /r4/ValueSet/$expand?url=http%3A%2F%2Fsnomed.info%2Fsct%3Ffhir_vs%3Decl%2F%3C%20763158003%20%3A%201142135004%20%3D%20%23abc&count=10`
   - **Observed**: Both Classic JS and PR `#489` accept invalid `#abc` and return HTTP `200` empty expansion; Rust strictly rejects with `400 INVALID_ECL` (`expected a number after '#'`).

---

## 4. PR `#489` `sqlite-v2` (`2d7451db`) Observations

1. **SNOMED `expressions = true` filter enumerates concepts instead of returning empty unclosed (`pdeep-r4-00442`, 4 cases)**:
   - **Reproducer**:
     ```http
     POST /r4/ValueSet/$expand
     Content-Type: application/fhir+json

     {"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:t268:sct-expr","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"expressions","op":"=","value":"true"}]}]}}},{"name":"count","valueInteger":5}]}
     ```
   - **Observed**: Classic JS `1fd53e86` and Rust both return HTTP `200` with empty `contains` (validation-modifier filter, `valueset-unclosed`), whereas PR `#489` `2d7451db` enumerates SNOMED concepts (`100005`, `101009`, ...).
2. **CPT `modifier = ...` filter not supported in Round-4 `cpt-2023-t1.db` (`gmx-{r3,r4,r5}-00741`, 3 cases)**:
   - Classic `tx/cs/cs-cpt.js:506` supports `property: "modifier", op: "="` (`"true"` -> `modifierList`, else -> `baseList`), while Round-4 `cpt-2023-t1.db` only defines `kind` and `modified`, so both PR `#489` and Rust return `422 FILTER_NOT_UNDERSTOOD`.
3. **Pre-PR-`#494` rebase drift**: `2d7451db` is rebased on `280b0906` (pre-PR `#494`), so `text/xml` returns `415` and STU3 `$translate` drops `product.code` compared to `1fd53e86` and Rust `88bb7ae`.

---

## 5. New Permanent `tx-fuzz` Tooling Added

- `crates/tx-fuzz/src/generators/adv_compare_matrix.rs` (`compare_matrix_deep`, alias `cmpx`, R3/R4/R5): curated cross-product of `ValueSet/$compare` (JSON, XML, GET, instance-level, form-urlencoded, quick-path vs expansion fallback, `activeOnly`/`useSupplement`/`displayLanguage`, SNOMED `?fhir_vs`/`isa`/`ecl`, VCL, LOINC, UCUM, errors).
- `crates/tx-fuzz/src/generators/adv_grammar_matrix.rs` (`grammar_matrix_deep`, alias `gmx`, R3/R4/R5): curated 500+ expression & grammar matrix across VCL (incl. embedded `vcl-tests.json`), SNOMED ECL 1.5–2.2 (incl. US complex-map refset `^ 6011000124106`), SNOMED SCG, ICD-11 post-coordination (MMS/ICF/Foundation), and CPT modifiers, with XML variants every 3rd request.
