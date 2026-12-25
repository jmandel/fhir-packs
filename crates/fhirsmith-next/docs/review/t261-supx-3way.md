# Task 261 Track 4 — Complex Supplement 3-Way Differential Fuzzer (`supplement_complex_deep` / `supx`)

## 1. Overview & Setup

This track built a seed-driven combinatorial 3-way differential fuzzer (`crates/tx-fuzz/src/adv_supplement_complex.rs`, family `supplement_complex_deep`, short alias `supx`) targeting complex CodeSystem supplement interactions across **FHIR R3 (`/r3`), R4 (`/r4`), and R5 (`/r5`)** in both **JSON** and **XML**, evaluated 3-way on the matched 16-edition matrix (`--profile aligned16`, plus installed global `loinc-supplement-uz`):

| Server | Version / Binary | Role |
|---|---|---|
| **Classic JS Oracle** | `origin/main` `604b9c39` (detached worktree, deleted on exit) | Classic-provider oracle (`snomed:` v21 mmap, `loinc:`, `rxnorm-v2:`, `cpt:`, `ndc:`, `icd11:`, `omop:`, `unii:`) |
| **PR `#489` `sqlite-v2` JS** | `eb98d1dc` (`task204/js`, `--js-v2-root`) | Unified `sqlite-v2:` JS server on `editions-r4dev-final/*.db` |
| **Rust (`fhirsmith-next`)** | Baseline `server-t260b` (`fce0eaa`) → Fixed `task261-supx-fuzzer` | Target server under test |

### Four Complex Supplement Axes Covered

1. **Axis 1 — `valueset-expansion-parameter` compose extensions + `useSupplement`**: HL7 SD (`http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter`) and FHIR Tools (`http://hl7.org/fhir/tools/StructureDefinition/valueset-expansion-parameter`) extensions (`useSupplement`, `displayLanguage`, `property`, `includeDesignations`, `activeOnly`, `excludeNotForUI`) crossed with caller `useSupplement`, root `valueset-supplement`, caller overrides, and matching/conflicting/stacked/unknown inline supplements in both `$expand` and `$validate-code`.
2. **Axis 2 — Multi-level Grouping ValueSets + Supplements**: 2- and 3-level `compose.include[].valueSet` trees (union, intersection, and `compose.exclude[].valueSet`) where outer ValueSets declare `valueset-supplement` or receive caller `useSupplement`/`displayLanguage` while importing child/grandchild ValueSets with different, version-pinned, or `valueset-expansion-parameter` supplements, tested in both `$expand` and `$validate-code`.
3. **Axis 3 — Cross-Cutting Supplement Filters, Excludes, VCL & Property Overrides**:
   - Edition filters (SNOMED ECL / `is-a`, LOINC `STATUS`/`SCALE_TYP`/`CLASS`, RxNorm `TTY`) intersected with supplement property filters (`=`, `in`, `not-in`, `regex`, `exists`), `compose.exclude` filtered on a *second* supplement's property, and text search (`filter=`).
   - VCL `of` (`{A1}.suppTarget`, `{A1;A1a}.suppTarget`) and `^` (`band^{gold,silver}`, `band~^{silver}`, `band^<vs>`, `^<vs>-<suppB>`) via `http://fhir.org/VCL?v1=...` + `useSupplement`.
   - Supplement `inactive` / `status` / `notSelectable` property overrides crossed with `activeOnly`, `excludeNotForUI`, `property=*` vs explicit `property=`, `includeDesignations`, `designation=` selectors, paging (`offset`/`count`), and a dedicated conflicting base-vs-supplement property URI probe under `property=*`.
4. **Axis 4 — Complex `$lookup` with Supplements**:
   - Explicit `property=` subsetting mixing base properties, derived hierarchy (`parent`/`child`), standard properties, URI-form property selectors, duplicates, and typed/multi-valued supplement properties (`valueCoding`, `valueBoolean`, `valueDecimal` [R4/R5], `valueDateTime`, `valueInteger`, `valueString`, `valueCode`).
   - `$lookup` on SNOMED SCG and ICD-11 post-coordinated expressions with active supplements (`useSupplement` + `displayLanguage` + `Accept-Language`).
   - Conflicting versioned (`supplements: http://cs|1.0`) vs unversioned (`supplements: http://cs`) supplements on multi-version inline CS and SNOMED (`Intl 20250201` vs `20260701`), via both `system`+`code` and `coding`.
   - Missing/unknown `useSupplement` combined with `property=` / `excludeNested=false` / `activeOnly=true`.
   - Installed global `loinc-supplement-uz` (`2.82`) stacked with inline LOINC supplements across `$lookup`, `$expand`, and `$validate-code`.

---

## 2. Headline 3-Way Results (Pre-Fix vs Post-Fix & Unseen Seed)

All runs executed with `scale=4`, `releases=r3,r4,r5`, `profile=aligned16`, `concurrency=8`, `failed_tasks=0`, `dropped_tasks=0`, `rust_500=0`:

| Run | Cases | Pair | Exact (`BYTE+CANON`) | Order | Semantic | Status | JS 500 (`UPSTREAM_JS_BUG` / `BOTH_5XX`) | Remaining Rust Bugs |
|---|---:|---|---:|---:|---:|---:|---:|---:|
| **Baseline (`seed=20270401`, `server-t260b`)** | 1,184 | Rust vs Classic JS | 840 / 1,119 (75.07%) | 3 | 190 | 86 | 65 | **4 root causes (~100 cases)** |
| | 1,184 | V2 JS vs Classic JS | 1,052 / 1,119 | 1 | 66 | 0 | 65 | — |
| | 1,184 | Rust vs V2 JS | 892 / 1,119 | 2 | 139 | 86 | 65 | — |
| **Post-Fix (`seed=20270401`, fixed Rust)** | 1,196 | Rust vs Classic JS | 940 / 1,186 (79.26%) | 1 | 114 | 131 | 10 | **0** |
| | 1,196 | V2 JS vs Classic JS | 1,120 / 1,186 | 0 | 66 | 0 | 10 | — |
| | 1,196 | Rust vs V2 JS | 997 / 1,186 | 10 | 48 | 131 | 10 | **0** |
| **Post-Fix Unseen (`seed=20270402`, fixed Rust)** | 1,196 | Rust vs Classic JS | 952 / 1,184 (80.41%) | 0 | 109 | 123 | 12 | **0** |
| | 1,196 | V2 JS vs Classic JS | 1,114 / 1,184 | 0 | 70 | 0 | 12 | — |
| | 1,196 | Rust vs V2 JS | 1,011 / 1,184 | 11 | 39 | 123 | 12 | **0** |

> Note: After baseline triage, `InlineSuite` aligned `supp_a`'s `category` property URI with the base CS (moving the conflicting-URI check to a dedicated `a3-override-expand-conflicting-prop-uri` subkind, +12 cases -> 1,196 total). This reduced JS 500 short-circuits from 65 -> 10–12 and unblocked all 55 Axis 2 grouping-VS `$expand` cases, which immediately surfaced Upstream JS Bug #5 below.

### Exact Accounting of All Non-Exact Cases (Post-Fix)

| Root-Cause Category | `seed=20270401` (256) | `seed=20270402` (244) | Verdict |
|---|---:|---:|---|
| **Upstream JS Bug #1**: `lookup.js:111` omits `txp.supplements` for `coding` `$lookup` | 11 | 11 | Genuine JS bug (both Classic & V2); Rust `200 OK` correct |
| **Upstream JS Bug #2**: `validate.js:308` ignores `valueset-expansion-parameter` `useSupplement` in `$validate-code` | 51 | 45 | Genuine JS bug (both Classic & V2); Rust consistent with `$expand` |
| **Upstream JS Bug #3**: `validate.js:475` ignores imported child VS `valueset-supplement` in `$validate-code` | 62 | 54 | Genuine JS bug (both Classic & V2); Rust `200 OK` correct |
| **Upstream JS Bug #4**: Uncaught JS `500` (`URL mismatch on expansion`) on conflicting base+supplement property URIs under `property=*` | 10 | 12 | Genuine JS 500 bug (both Classic & V2); Rust clean `400 invalid` |
| **Upstream JS Bug #5**: `expand.js:2570` outer grouping VS without direct `system` include fails `422 VALUESET_SUPPLEMENT_MISSING` | 55 | 52 | Genuine JS bug (both Classic & V2); Rust `200 OK` correct |
| **PR `#489` `sqlite-v2` JS vs Classic JS Oracle divergences** (Rust == V2 EXACT on 57/66 in s1 & 59/70 in s2; remaining 9 / 11 are `a2-expand-sct-grouping-supp-excl` `ORDER_ONLY_DIFF` under `fhirsmith_expansion_order=false`) | 66 | 70 | V2 vs Classic provider/data differences (4 categories below) |
| **Non-semantic R3 secondary-coding issue order** (`supx-r3-00087`) | 1 | 0 | `ORDER_ONLY_DIFF` on R3 `administrative-gender` draft warning vs not-in-VS |
| **Genuine Rust Bugs Remaining** | **0** | **0** | **All 4 uncovered Rust bugs fixed & regression-tested** |

---

## 3. Genuine Rust Bugs Uncovered & Fixed (4 Root Causes)

All 4 bugs were fixed surgically in `wt-supx` and locked in with 5 offline deterministic regression tests in `tests/answers_task261_supx.rs`:

1. **Supplement `notSelectable` / `status` / `inactive` properties leaked into base concept flags in `$expand` and were dropped in `$lookup`** (`src/fact.rs`, `src/catalog/supplements.rs`, `src/engine/expand.rs`, `src/engine/lookup.rs`):
   - *Symptom*: 60+ baseline diffs (`a1-expand-sct-vsep-all-flags`, `a3-override-expand-*`, `a3-sct-ecl-supp-excl-expand-*`, `a4-lookup-loinc-uz-stacked-in-uz-and-inline-inactive`). Rust dropped selectable concepts under `excludeNotForUI=true`, emitted spurious `contains[].abstract: true` when a supplement set `notSelectable=true`, read supplement `status` as base status, and dropped a supplement's `inactive` property on non-resource systems (e.g. LOINC `718-7`) in `$lookup`.
   - *Fix*: Added `from_supplement: bool` to `fact::Property` (set in `supplements.rs::apply_facts`), ignored `from_supplement` properties in `Fact::is_abstract()` and `expand.rs` base-status derivation (matching `cs-cs.js:550, 666`), and emitted `from_supplement` `inactive`/`notSelectable` properties in `lookup.rs` matching `lookup.js:444-472`.
   - *Regression tests*: `supplement_not_selectable_and_status_do_not_override_base_in_expand`, `lookup_emits_supplement_inactive_property_on_non_resource_system`.

2. **VCL `in-vs` (`^vs`) and `of` (`v.p`) supplement filters recorded `used-supplement` unconditionally even when `total == 0`** (`src/catalog/selection.rs`):
   - *Symptom*: 11/11 baseline diffs in `a3-expand-vcl-in-vs-supp-prop`. Unlike standard supplement filters (`selection.rs:1374`), `eval_of_supplement` and `eval_in_vs_supplement` called `record_selection_layer(l)` before checking whether any code matched.
   - *Fix*: Record the selection layer only when that supplement actually contributes at least one matching candidate/hit.
   - *Regression test*: `vcl_in_vs_supplement_filter_omits_used_supplement_when_zero_matches`.

3. **Multi-version `tx-resource` supplement resolution differed from upstream `worker.js` `#oneVersionEach`** (`src/catalog/supplements.rs`):
   - *Symptom*: 20 baseline diffs (`a1-expand-vsep-vs-caller-version-conflict` [10] and `a1-expand-vsep-plus-override-activeonly-ui` [10]). When both `v1.0` and `v2.0` of a supplement were supplied via `tx-resource`, Rust let the last `tx-resource` overwrite the first and resolved conflicting pinned requests in `requested` order instead of resource-list order.
   - *Fix*: Updated `View::layers` to group by supplement URL and follow `worker.js:352-378` `#oneVersionEach`: first matching pinned `url|version` in scope, then first request-scope (`tx-resource`) supplement, then highest server-installed version.
   - *Regression test*: `multi_version_tx_resource_supplement_picks_first_matching_like_upstream`.

4. **Excluded imported ValueSets (`compose.exclude[].valueSet`) leaked `used-supplement` into the outer expansion** (`src/catalog.rs`, `src/engine/compose.rs`):
   - *Symptom*: 9 baseline diffs in `a2-expand-sct-grouping-supp-excl` (`supx-r3-00083`). Compiling an excluded imported ValueSet shared the parent expansion's `selection_sources`, so `check_excluded_imports` pushed the excluded child's supplement into the outer expansion's `used-supplement` (whereas `expand.js:1138` `excludeValueSet` runs in isolation and does not copy `used-supplement`).
   - *Fix*: Added `View::without_selection_sources()` and detached `selection_sources` when compiling `key == "exclude"` imports in `compose::compile`.
   - *Regression test*: `excluded_imported_valueset_does_not_leak_used_supplement`.

---

## 4. Genuine Upstream JS Bugs (Classic JS `604b9c39` & PR `#489` `sqlite-v2` JS `eb98d1dc`)

All 5 bugs reproduce identically in **both** Classic JS `604b9c39` and PR `#489` `sqlite-v2` JS `eb98d1dc`, while Rust handles every case cleanly.

### Upstream JS Bug #1 — `tx/workers/lookup.js:111`: `$lookup` with `coding` parameter drops `txp.supplements`
- **Root cause**: `handleTypeLevelLookup` calls `this.findCodeSystem(coding.system, coding.version || '', txp, ['complete', 'fragment'], true)` on the `coding` branch (missing `txp.supplements` and mis-ordering positional arguments), unlike line 117 (`system`+`code`) which passes `null, true, false, false, txp.supplements`. Line 142 then checks `txp.supplements` against the provider and throws `400 VALUESET_SUPPLEMENT_MISSING`.
- **Reproducer** (`POST /r4/CodeSystem/$lookup`, `Content-Type: application/fhir+json`):
```json
{
  "resourceType": "Parameters",
  "parameter": [
    {"name": "coding", "valueCoding": {"system": "http://example.org/cs/base", "version": "2.0", "code": "A1"}},
    {"name": "useSupplement", "valueCanonical": "http://example.org/cs/supp"},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/base", "version": "2.0", "status": "active", "content": "complete", "concept": [{"code": "A1", "display": "Alpha"}]}},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/supp", "version": "1.0", "status": "active", "language": "fr", "content": "supplement", "supplements": "http://example.org/cs/base", "concept": [{"code": "A1", "display": "Alpha FR"}]}}
  ]
}
```
- **Observed**: Rust returns `200 OK` with `used-supplement` and French designation; Classic JS & V2 JS both return `400 OperationOutcome` (`VALUESET_SUPPLEMENT_MISSING`).

### Upstream JS Bug #2 — `tx/workers/validate.js:308`: `valueset-expansion-parameter` `useSupplement` ignored in `$validate-code`
- **Root cause**: `ValueSetChecker.seeValueSet()` calls `this.params.seeParameter(n, v, false)`, which adds `useSupplement` to `this.params.supplements`, never copying it into `this.worker.requiredSupplements` (which every `findCodeSystem` and `checkSupplementsExist` call in `validate.js` reads). By contrast, `expand.js:2448` copies `this.params.supplements` into `this.requiredSupplements`.
- **Reproducer** (`POST /r4/ValueSet/$validate-code`):
```json
{
  "resourceType": "Parameters",
  "parameter": [
    {"name": "valueSet", "resource": {
      "resourceType": "ValueSet", "url": "http://example.org/vs/vsep-supp", "status": "active",
      "compose": {
        "extension": [
          {"url": "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter", "extension": [{"url": "name", "valueString": "useSupplement"}, {"url": "value", "valueCanonical": "http://example.org/cs/supp|1.0"}]},
          {"url": "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter", "extension": [{"url": "name", "valueString": "displayLanguage"}, {"url": "value", "valueCode": "de"}]}
        ],
        "include": [{"system": "http://example.org/cs/base", "version": "1.0"}]
      }
    }},
    {"name": "system", "valueUri": "http://example.org/cs/base"},
    {"name": "code", "valueCode": "A1"},
    {"name": "display", "valueString": "Wrong"},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/base", "version": "1.0", "status": "active", "language": "en", "content": "complete", "concept": [{"code": "A1", "display": "Alpha"}]}},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/supp", "version": "1.0", "status": "active", "language": "de", "content": "supplement", "supplements": "http://example.org/cs/base", "concept": [{"code": "A1", "display": "Alpha DE"}]}}
  ]
}
```
- **Observed**: Rust loads the VSEP supplement and reports valid display `'Alpha DE' (de)` (and returns `422 VALUESET_SUPPLEMENT_MISSING` if VSEP names an unknown supplement); Classic JS & V2 JS ignore the VSEP `useSupplement` completely (`NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR`, and return `200 OK` even when VSEP names a non-existent supplement).

### Upstream JS Bug #3 — `tx/workers/validate.js:475-478`: Imported child ValueSets' `valueset-supplement` extensions ignored in `$validate-code`
- **Root cause**: `doValidationVS` (`validate.js:2912`) reads `valueset-supplement` extensions only from the root ValueSet. When `prepareConceptSet` (`validate.js:475`) constructs a child `ValueSetChecker` for an imported ValueSet, it never collects the child's `valueset-supplement` extensions into `requiredSupplements`.
- **Reproducer** (`POST /r4/ValueSet/$validate-code`):
```json
{
  "resourceType": "Parameters",
  "parameter": [
    {"name": "valueSet", "resource": {"resourceType": "ValueSet", "url": "http://example.org/vs/outer", "status": "active", "compose": {"include": [{"valueSet": ["http://example.org/vs/child"]}]}}},
    {"name": "system", "valueUri": "http://snomed.info/sct"},
    {"name": "code", "valueCode": "195967001"},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/sct-supp", "version": "1.0", "status": "active", "content": "supplement", "supplements": "http://snomed.info/sct", "property": [{"code": "triageBand", "type": "code"}], "concept": [{"code": "195967001", "property": [{"code": "triageBand", "valueCode": "urgent"}]}]}},
    {"name": "tx-resource", "resource": {"resourceType": "ValueSet", "url": "http://example.org/vs/child", "status": "active", "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": "http://example.org/cs/sct-supp"}], "compose": {"include": [{"system": "http://snomed.info/sct", "filter": [{"property": "concept", "op": "is-a", "value": "404684003"}, {"property": "triageBand", "op": "=", "value": "urgent"}]}]}}}
  ]
}
```
- **Observed**: Rust returns `200 OK` (`result=true`); Classic JS & V2 JS both fail with `422 FILTER_NOT_UNDERSTOOD` (`The filter "triageBand = urgent" is not understood or supported`).

### Upstream JS Bug #4 — Uncaught HTTP `500` on conflicting base vs supplement property URIs under `property=*`
- **Root cause**: When a base CodeSystem declares property `category` with URI `urn:a` and a supplement declares property `category` with URI `urn:b`, `$expand` with `property=*` throws a raw `Error("URL mismatch on expansion: urn:a vs urn:b for code category")` in JS, returning HTTP `500 exception`.
- **Reproducer**: `POST /r4/ValueSet/$expand` with `property=*`, base CS defining `{code: "category", uri: "urn:a", type: "string"}` on `A1`, and supplement defining `{code: "category", uri: "urn:b", type: "string"}` on `A1`.
- **Observed**: Rust returns clean `400 invalid` (`"Conflicting declarations for expansion property 'category'"`); Classic JS & V2 JS both crash with HTTP `500`.

### Upstream JS Bug #5 — `tx/workers/expand.js:2570`: Outer grouping ValueSet with `valueset-supplement` / `useSupplement` fails `422 VALUESET_SUPPLEMENT_MISSING`
- **Root cause**: An outer grouping ValueSet whose `compose.include` only imports child ValueSets (`compose.include[].valueSet`, no direct `system`) adds its `valueset-supplement` / `useSupplement` entries to `this.requiredSupplements` (`expand.js:2448-2451`). Imported children expand in separate child `ValueSetExpander` instances whose `usedSupplements` are never propagated back to the outer expander, so `expand.js:2570` finds `this.usedSupplements` empty and rejects the expansion with `422 VALUESET_SUPPLEMENT_MISSING`.
- **Reproducer** (`POST /r4/ValueSet/$expand`):
```json
{
  "resourceType": "Parameters",
  "parameter": [
    {"name": "valueSet", "resource": {"resourceType": "ValueSet", "url": "http://example.org/vs/outer", "status": "active", "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": "http://example.org/cs/supp"}], "compose": {"include": [{"valueSet": ["http://example.org/vs/child"]}]}}},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/base", "version": "1.0", "status": "active", "content": "complete", "concept": [{"code": "A1", "display": "Alpha"}]}},
    {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://example.org/cs/supp", "version": "1.0", "status": "active", "language": "fr", "content": "supplement", "supplements": "http://example.org/cs/base", "concept": [{"code": "A1", "display": "Alpha FR"}]}},
    {"name": "tx-resource", "resource": {"resourceType": "ValueSet", "url": "http://example.org/vs/child", "status": "active", "compose": {"include": [{"system": "http://example.org/cs/base", "version": "1.0"}]}}}
  ]
}
```
- **Observed**: Rust returns `200 OK` with `A1` expanded; Classic JS & V2 JS both fail with `422 VALUESET_SUPPLEMENT_MISSING` (`Required supplement not found: http://example.org/cs/supp`).

---

## 5. PR `#489` `sqlite-v2` JS vs Classic JS Oracle Divergences (66–70 cases)

On every category below, **Rust matches PR `#489` `sqlite-v2` JS** (`BYTE_EXACT` / `CANONICAL_EXACT`, except `ORDER_ONLY_DIFF` on `a2-expand-sct-grouping-supp-excl` when `fhirsmith_expansion_order=false`):

1. **SNOMED CT supplement display selection in `$expand`** (`a3-sct-ecl-supp-excl-expand-*` + `a2-expand-sct-grouping-supp-excl`, 19–20 cases):
   - *Reproducer*: `POST /r4/ValueSet/$expand` on SNOMED ECL `<< 404684003` + `triageBand=urgent` with a French SNOMED supplement (`195967001` -> `"Asthme Chronique Supx"`) and `displayLanguage=fr`.
   - *Observed*: PR `#489` `sqlite-v2` JS & Rust emit `"Asthme Chronique Supx"`; Classic JS `snomed:` ignores the supplement's French display and emits English `"Asthma"`. (PR `#489` V2 improvement over Classic JS.)
2. **RxNorm text search (`filter=`) across supplement designations** (`a3-rxnorm-tty-supp-text-filter`, 4–9 cases):
   - *Reproducer*: `POST /r4/ValueSet/$expand` on RxNorm `TTY in IN,SCD` + `formularyTier=tier1` + `filter=Paracetamol` + `displayLanguage=fr` with an inline RxNorm supplement giving `161` (`acetaminophen`) display `"Paracetamol Supx"`.
   - *Observed*: PR `#489` `sqlite-v2` JS & Rust return `total: 1` (`161: Paracetamol Supx`); Classic JS pre-PR-#489 `rxnorm-v2:` returns `total: 0` (does not search supplement terms). (PR `#489` V2 improvement over Classic JS.)
3. **`used-supplement` parameter on empty (`total: 0`) SNOMED/LOINC text-filtered expansions** (`a3-sct-ecl-supp-text-filter` + `a3-loinc-axis-supp-text-filter`, 18–21 cases):
   - *Reproducer*: `POST /r4/ValueSet/$expand` on SNOMED/LOINC filter + supplement filter + `compose.exclude` supplement filter + `filter=` matching 0 codes (`total: 0`).
   - *Observed*: PR `#489` `sqlite-v2` JS & Rust omit `used-supplement` when `total == 0`; Classic JS `snomed:` / `loinc:` still emit `used-supplement` from the exclude-filter evaluation pass.
4. **ICD-11 MMS `$lookup` language & post-coordination labels** (`a4-lookup-icd11-*`, 22–23 cases):
   - *Reproducer*: `POST /r4/CodeSystem/$lookup` on `http://id.who.int/icd/release/11/mms` code `NA00.2&XK8G` with `displayLanguage=en`, `Accept-Language: fr, es;q=0.8`, and an inline ICD-11 supplement.
   - *Observed*: PR `#489` `sqlite-v2` JS & Rust are `BYTE_EXACT` (`icd11-mms-2026-01-t1.db` carries English native labels; supplement translations layer on top). Classic JS `icd11-2026-01-c.db` carries French native definitions/displays and, when `Accept-Language: fr` accompanies `displayLanguage=en`, treats `'fr'` as the default language and emits a spurious warning (`"There is no display in the language 'en' ... so the display is in the default language 'fr'"`).
