# FHIRsmith Upstream Bug Triage (R4 / R5)

> **Status Update (2026-12-06, audited live against `HealthIntersections/FHIRsmith` `origin/main` `585781b4`)**:
> **All 34 issues (`A1–A16`, `B1–B18`) plus `N1` have been resolved in upstream `origin/main`** (`31 FIXED`, `3 CHANGED (defensible)` in `66b25c2e`..`fdc241a0`, followed by `3eccc57e` for `A13` `$closure` supplement display, `1b5a4902` for `B1` nested `Coding`/`CodeableConcept` types, `fb49e05b` for `A8` stored expansions, and `6bcb5bf6` for `N1` package cache versioning).
> Live verification at `fdc241a0` is recorded in [upstream-sweep-verification-20261204.md](review/upstream-sweep-verification-20261204.md); post-`fdc241a0` fixes (`A13`, `B1`, `N1`), **33 newly discovered upstream issues (`045`–`058`, `064`–`082`)** (bringing `origin/main` `585781b4` to **72 distinct issues: 37 Resolved, 35 Open**), and **22 `sqlite-v2` PR #489 fixes** (all fixed and pushed through `fec10d4a`, synced with `origin/main` `585781b4`) are tracked in [UPSTREAM-PARITY-BUGS.md](../UPSTREAM-PARITY-BUGS.md).

Consolidated triage list of **34 distinct issues** in `HealthIntersections/FHIRsmith`:

- **31 of 34 issues** were originally independently reproduced live against `main` at commit `ed76351` (tested on local loopback R4 and R5 instances on 2026-12-02), and all 34 were subsequently verified resolved against `fdc241a0`–`223d6ee2` (2026-12-04 / 2026-12-05).

Issues are grouped into **Tier A (16 high-signal bugs: 500 crashes, data loss, invalid FHIR output, wrong results)** and **Tier B (18 smaller bugs, edge cases, and spec/design calls)**, with shared root causes merged.
In all `curl` examples below, `$BASE` is the server root (e.g. `http://127.0.0.1:8080`).

---

## Master Triage Table

### Tier A — High-Signal Bugs (Data Loss, Invalid FHIR Output, 500 Crashes, Wrong Results)

| ID | Area | Summary | Impact | Repro Status | Resolution (`origin/main` `223d6ee2`) |
|---|---|---|---|---|---|
| **A1** | `$compare` | `GET /ValueSet/$compare` always fails with `params must be provided` `[ref: 026]` | HTTP 500 on every GET | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A2** | Filters | Invalid filter values on BCP-47, MIME, and SNOMED throw raw `Error` `[ref: 020]` | HTTP 500 instead of 4xx | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A3** | ConceptMap | R4→R5→R4 round-trip drops `target.product` on `unmatched` targets `[ref: 017]` | Silent data loss on core R4 `ConceptMap/102` | Live (`ed76351`) | **FIXED** (`66b25c2e`; stale cache `N1` fixed `6bcb5bf6`) |
| **A4** | `$translate` | R5 `$translate` reads R4 `property` instead of `attribute` on `match.product` `[ref: 028]` | Invalid FHIR output (empty `element` part) | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A5** | `$translate` | `$translate` omits `Extensions.checkNoModifiers` on `ConceptMap` `[ref: 036]` | FHIR `modifierExtension` safety violation | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A6** | OMOP / `$expand` | OMOP `$expand` emits `valueDate` in R5 `expansion.contains.property` `[ref: 007]` | Invalid R5 FHIR output (`dateTime` only) | Live (`ed76351`) | **FIXED** (`66b25c2e` / `70454ab9`, verified `fdc241a0` + `223d6ee2`) |
| **A7** | `$subsumes` | Instance `/CodeSystem/{id}/$subsumes` 404 emits issue code `"not found"` (space) `[ref: 027]` | Invalid FHIR `IssueType` code | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A8** | `$expand` | Stored-expansion ValueSet (no `.compose`) ignores `count`, `offset`, `filter`, `activeOnly` `[ref: 001]` | Wrong expansion results | Live (`ed76351`) | **FIXED** (`66b25c2e`, refined `fb49e05b`) |
| **A9** | `$expand` | `count=0` fast path skips `activeOnly`, `excludeNotForUI`, and multi-include deduplication `[ref: 008/023/029]` | Wrong `expansion.total` | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A10** | `$expand` | `activeOnly=true` with a text `filter` returns inactive concepts `[ref: 030]` | Wrong expansion results | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A11** | `$expand` | `importValueSet` silently drops `contained` / `expansion-issue` warnings from imported ValueSets `[ref: 043]` | Silent loss of expansion warnings | Observed (`dd79eac`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A12** | Supplements | Built-in providers drop supplement properties in `$lookup` / `$expand` `[ref: 022]` | Missing supplement properties | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A13** | Supplements | `_displayFromSupplements` uses `for...in` on an Array and skips language-less supplements `[ref: 034]` | Wrong display in `$closure` / `$lookup` | Live (`ed76351`) | **FIXED** (`66b25c2e` + **`3eccc57e`** for `$closure`, live-verified `223d6ee2`) |
| **A14** | `$lookup` | `parent`/`child` `description` ignores `displayLanguage` parameter `[ref: 006]` | Mixed languages in one `$lookup` response | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0`; see new `053b` for empty `description: ""`) |
| **A15** | UCUM | UCUM parser accepts illegal double-solidus `mg//dL` with HTTP 200 `[ref: 042]` | False-positive subsumption / validation | Observed (`dd79eac`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **A16** | VCL | VCL parser rejects `urn:` URIs, drops `(system)` before bracketed filter, leaks nested exclusion globally `[ref: 041]` | Broken VCL parsing / wrong ValueSet semantics | Live (`ed76351`) | **FIXED** (`66b25c2e` / `06fc06f7`; see new `045` `and-code-filter` & `051` lone-surrogate JSON) |

### Tier B — Smaller Bugs, Edge Cases & Spec/Design Calls

| ID | Area | Summary | Impact | Repro Status | Resolution (`origin/main` `223d6ee2`) |
|---|---|---|---|---|---|
| **B1** | Validation | Wrong primitive `value[x]` types crash with HTTP 500 or echo non-string JSON (`valueCode: 42`) `[ref: 016]` | HTTP 500 / invalid JSON on malformed input | Live (`ed76351`) | **FIXED** (`66b25c2e` + **`1b5a4902`** for nested `Coding`/`CodeableConcept`, live-verified `223d6ee2`; see new `049` for multi-`value[x]` bypass) |
| **B2** | Parameters | `seeVersionRule` accepts `url\|` and `\|version`, and throws HTTP 500 when `\|` is absent `[ref: 038]` | HTTP 500 on malformed param; silent bad rule | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B3** | `$batch-validate-code` | Ignores top-level `cache-id` body parameter (reads `X-Cache-Id` header only) `[ref: 015]` | Cache silently ignored; invalid ID not rejected | Live (`ed76351`) | **CHANGED (defensible)** (`66b25c2e`: `cache-id` param withdrawn → 400; `X-Cache-Id` works) |
| **B4** | `$expand` | Duplicate `valueset-unclosed` extension emitted once per fragment compose clause `[ref: 002]` | Violates R4 extension cardinality (`0..1`) | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B5** | BCP-13 MIME | MIME parser accepts empty parameter name (`text/plain; =v`) and splits inside quoted strings (`foo="a;b"`) `[ref: 019/035]` | False-positive validation / corrupted normalized code | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B6** | SNOMED ECL | Reverse `Is-a` refinement (`* : R 116680003 = X`) returns 0 concepts while forward works `[ref: 010]` | Asymmetric / wrong ECL result | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B7** | SNOMED ECL | Lexer rejects unspaced dotted attribute (`A.B`); parser accepts unparenthesized `A MINUS B MINUS C` `[ref: 039]` | False-negative on valid ECL; lenient grammar | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B8** | SNOMED SCG | Simple expressions with `<<<`/`===` or `\|term\|` skip normalization (`normalized-code` omitted) `[ref: 013]` | Missing normalization on simple expressions | Live (`ed76351`) | **FIXED** (`66b25c2e`; `<<<` kept in normal form by design) |
| **B9** | SNOMED SCG | Post-coordinated `$lookup` emits refinement attributes even when omitted from requested `property` `[ref: 031]` | Unrequested properties returned | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B10** | `$validate-code` | Displayless synonym-only concept prints `"Valid display is one of 0 choices:  (for the language(s) '--')"` `[ref: 044]` | Broken message text & warning downgrade | Observed (`dd79eac`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B11** | `$validate-code` | Wrong-display message omits `designation-usage#display` designations from valid choices `[ref: 012]` | Incomplete wrong-display hint | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B12** | Diagnostics | `listVersions` advertises rejected `example`/`not-present` CodeSystem version as "Valid versions" `[ref: 003]` | Misleading error message | Live (`ed76351`) | **CHANGED (defensible)** (`66b25c2e`: annotated unusable `CODESYSTEM_VERSION_NOT_USABLE`) |
| **B13** | Diagnostics | Versionless fragment CodeSystem prints `version 'null'` in unknown-code warning `[ref: 032]` | Literal `'null'` in message | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B14** | UCUM | Wrong-display message for UCUM `"1"` duplicates `'1' (en) or '1' (en)` `[ref: 033]` | Duplicate choice in message | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B15** | `$expand` | Imported ValueSet rows drop `contains[].version` when outer ValueSet mixes versions `[ref: 009]` | Cosmetic inconsistency | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B16** | `$subsumes` / `$closure` | *(Spec reading)* Answers from concept nesting regardless of `hierarchyMeaning` (`part-of`, `grouped-by`) `[ref: 004]` | Spec interpretation call | Live (`ed76351`) | **CHANGED (defensible)** (`66b25c2e`: `$subsumes` 422, `$closure` ignores; `$compare` `subsumesTest` still ignores) |
| **B17** | Filters | *(Feature request)* `concept generalizes` filter operator not supported on FHIR `CodeSystem` resources `[ref: 024]` | Missing standard FHIR filter operator | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`) |
| **B18** | Filters | *(Possibly intentional)* `child exists` filter result overwritten when CodeSystem declares a `child` property `[ref: 037]` | Design call: declared vs built-in property | Live (`ed76351`) | **FIXED** (`66b25c2e`, verified `fdc241a0` + `223d6ee2`; see new `053c` for `parent exists`) |

---

## Tier A — High-Signal Bugs

### A1. `GET /ValueSet/$compare` always returns HTTP 500 `[ref: 026]`
- **What happens**: Both GET handlers in `CompareWorker` initialize `let params = req.body` instead of building a `Parameters` object from `req.query`, so every GET request crashes with `params must be provided`.
- **Upstream code**: `tx/workers/compare.js:92, 113` (at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s "$BASE/r4/ValueSet/\$compare?thisUrl=http%3A//hl7.org/fhir/ValueSet/administrative-gender&otherUrl=http%3A//hl7.org/fhir/ValueSet/administrative-gender"
```
- **Observed**: HTTP `500` `OperationOutcome` (`code: "exception"`, `"params must be provided"`).
- **Expected**: HTTP `200` comparison result (or `400` if a required parameter is missing), never HTTP `500`.

---

### A2. Invalid filter values on BCP-47, MIME, and SNOMED throw raw `Error` (HTTP 500) `[ref: 020]`
- **What happens**: Alongside sibling checks that properly throw a 422 `Issue`, invalid filter values in BCP-47 (`language = notalang`), BCP-13 MIME (`registered = maybe`), and SNOMED (`inactive = maybe`) throw raw `new Error(...)`, surfacing as HTTP `500` server exceptions.
- **Upstream code**: `tx/cs/cs-lang.js:532, 544`, `tx/cs/cs-mimetypes.js:567, 570, 573, 630`, `tx/cs/cs-snomed.js:4212, 4268` (at `ed76351`)
- **Minimal reproducer**:
```bash
# BCP-47
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/t","status":"active","compose":{"include":[{"system":"urn:ietf:bcp:47","filter":[{"property":"language","op":"=","value":"notalang"}]}]}}}]}'
# MIME (same pattern with system "urn:ietf:bcp:13", filter registered = maybe)
# SNOMED (same pattern with system "http://snomed.info/sct", filter inactive = maybe)
```
- **Observed**: HTTP `500` `OperationOutcome` (`code: "exception"`) for all three (`'notalang' is not a valid language subtag...`, `Invalid registered filter 'maybe'...`, `Invalid filter value: maybe`).
- **Expected**: HTTP `400` or `422` `OperationOutcome` (`not-supported` / `invalid`), never HTTP `500`.

---

### A3. R4→R5→R4 `ConceptMap` round-trip drops `target.product` on `unmatched` targets `[ref: 017]`
- **What happens**: When an R4 `ConceptMap` is converted internally to R5 and back to R4, codeless targets with `equivalence: "unmatched"` are converted to `noMap: true` keeping only `comment`, silently dropping `target.product`. This causes silent data loss on the core FHIR R4 resource `ConceptMap/102` (7 of 93 `product` entries lost).
- **Upstream code**: `tx/xversion/xv-conceptmap.js:117-137, 219-248` (`conceptMapToR5`, `elementFromR5` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s "$BASE/r4/ConceptMap?url=http%3A%2F%2Fhl7.org%2Ffhir%2FConceptMap%2F102"
```
- **Observed**: HTTP `200`; served `ConceptMap/102` contains only `86` targets with `product` (all 7 `unmatched` codeless targets lose their `product` array).
- **Expected**: All `93` `target.product` arrays from the source R4 package resource preserved intact.

---

### A4. R5 `$translate` `match.product` reads R4 `property` instead of R5 `attribute` `[ref: 028]`
- **What happens**: When serializing `match.product` in `$translate`, the worker reads R4's `prod.property` / `prod.system` / `prod.value` instead of R5's `attribute` / `value[x]`, emitting an invalid `part` with `name: "element"` and no value alongside an empty `valueCoding: {}`.
- **Upstream code**: `tx/workers/translate.js:568-585` (at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r5/ConceptMap/\$translate" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cm/prod"},{"name":"system","valueUri":"http://example.org/src"},{"name":"sourceCode","valueCode":"A1"},{"name":"tx-resource","resource":{"resourceType":"ConceptMap","url":"http://example.org/cm/prod","version":"1.0","status":"active","group":[{"source":"http://example.org/src","target":"http://example.org/tgt","element":[{"code":"A1","target":[{"code":"B1","relationship":"equivalent","product":[{"attribute":"http://example.org/attr/out","valueCode":"child-dose"}]}]}]}]}}]}'
```
- **Observed**: HTTP `200`; `match.product` emits `{"name":"product","part":[{"name":"element"},{"name":"concept","valueCoding":{}}]}` (invalid FHIR `Parameters.parameter.part`).
- **Expected**: Valid R5 `product` parts populated from `attribute` (`http://example.org/attr/out`) and `valueCode` (`child-dose`).

---

### A5. `$translate` ignores unknown `modifierExtension` on `ConceptMap` `[ref: 036]`
- **What happens**: Unlike `$expand`, `$validate-code`, and `$compare`, `TranslateWorker` never calls `Extensions.checkNoModifiers(...)`, so a `ConceptMap` carrying an unrecognized `modifierExtension` is executed without error.
- **Upstream code**: `tx/workers/translate.js` (missing `Extensions.checkNoModifiers` calls; compare `tx/workers/expand.js:2176`, `tx/workers/validate.js:349`, `tx/workers/compare.js:184` at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro: ConceptMap with unknown modifierExtension
curl -s -X POST "$BASE/r4/ConceptMap/\$translate" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cm/mod"},{"name":"system","valueUri":"http://example.org/src"},{"name":"code","valueCode":"A1"},{"name":"tx-resource","resource":{"resourceType":"ConceptMap","url":"http://example.org/cm/mod","version":"1.0","status":"active","modifierExtension":[{"url":"http://example.org/ext/unknown-modifier","valueBoolean":true}],"group":[{"source":"http://example.org/src","target":"http://example.org/tgt","element":[{"code":"A1","target":[{"code":"B1","equivalence":"equivalent"}]}]}]}}]}'

# Control: $expand on a ValueSet with the same unknown modifierExtension
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/demo","status":"active","modifierExtension":[{"url":"http://example.org/ext/unknown-modifier","valueBoolean":true}],"compose":{"include":[{"system":"http://hl7.org/fhir/administrative-gender"}]}}}]}'
```
- **Observed**: `$translate` returns HTTP `200` (`result: true`); control `$expand` returns HTTP `422` (`ValueSet has a modifier extension that isn't understood`).
- **Expected**: `$translate` rejects unknown `modifierExtension` with HTTP `422`, matching `$expand`/`$validate-code`/`$compare`.

---

### A6. OMOP `$expand` emits `valueDate` in R5 `expansion.contains.property` `[ref: 007]`
- **What happens**: The OMOP provider builds `valid-start-date` and `valid-end-date` with `valueDate`, which is then copied directly into R5 `ValueSet.expansion.contains.property.value[x]`. FHIR R5 allows `valueDateTime` there, not `valueDate`.
- **Upstream code**: `tx/cs/cs-omop.js:336-340, 432-444` (`#addDateProperty` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r5/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/omop","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org","concept":[{"code":"3000483"}]}]}}},{"name":"property","valueCode":"*"}]}'
```
- **Observed**: HTTP `200`; `expansion.contains[0].property` emits `{"code":"valid-start-date","valueDate":"..."}` and `{"code":"valid-end-date","valueDate":"..."}`.
- **Expected**: Valid R5 `valueDateTime` (the `value[x]` choice on `ValueSet.expansion.contains.property` is `code | Coding | string | integer | boolean | dateTime | decimal`).

---

### A7. Instance `/CodeSystem/{id}/$subsumes` 404 emits invalid FHIR issue code `"not found"` `[ref: 027]`
- **What happens**: When an instance-level `$subsumes` request targets an unknown `CodeSystem/{id}`, `SubsumesWorker` passes `'not found'` (with a space) instead of `'not-found'` to `new Issue(...)`, which also leaves `tx-issue-type` defaulting to `invalid-data`.
- **Upstream code**: `tx/workers/subsumes.js:167` (at `ed76351`; compare `lookup.js` which uses `'not-found'`)
- **Minimal reproducer**:
```bash
curl -s "$BASE/r4/CodeSystem/no-such-id/\$subsumes?codeA=male&codeB=female"
```
- **Observed**: HTTP `404` `OperationOutcome` with `issue[0].code: "not found"` (space) and `tx-issue-type: "invalid-data"`.
- **Expected**: Valid FHIR `IssueType` code `"not-found"` and `tx-issue-type: "not-found"`.

---

### A8. Stored-expansion ValueSet (no `.compose`): `$expand` ignores `count`, `offset`, `filter`, `activeOnly` `[ref: 001]`
- **What happens**: When a `ValueSet` has an `.expansion` and no `.compose`, `useStoredExpansion` returns the stored expansion verbatim, silently ignoring `count`, `offset`, `filter`, `activeOnly`, and `excludeNotForUI`.
- **Upstream code**: `tx/workers/expand.js:2087, 2181-2216` (`useStoredExpansion`, `expandSeen` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/stored","status":"active","expansion":{"identifier":"urn:uuid:11111111-1111-4111-8111-111111111111","timestamp":"2020-01-01T00:00:00Z","total":3,"contains":[{"system":"http://hl7.org/fhir/administrative-gender","code":"male","display":"Male"},{"system":"http://hl7.org/fhir/administrative-gender","code":"female","display":"Female"},{"system":"http://hl7.org/fhir/administrative-gender","code":"other","display":"Other","inactive":true}]}}},{"name":"count","valueInteger":1}]}'
```
*(Same behavior with `filter="male"` or `activeOnly=true`.)*
- **Observed**: HTTP `200` returning all 3 stored codes (`male`, `female`, `other`) with original `identifier` and `timestamp`, ignoring `count=1` (and ignoring `filter` / `activeOnly`).
- **Expected**: Per FHIR `valueset.html` (stored expansions), keep the stored-expansion fallback when consistent, but when request parameters diverge and there is no `.compose`, either apply the parameters or return an error rather than silently ignoring them.

---

### A9. `$expand` `count=0` fast path skips `activeOnly`, `excludeNotForUI`, and multi-include deduplication `[ref: 008/023/029]`
- **What happens**: When `count=0`, `expand.js` takes a count-only shortcut that adds `cs.totalCount()` directly without filtering inactive concepts (`activeOnly=true`), without filtering abstract concepts (`excludeNotForUI=true`), and without deduplicating overlapping `compose.include` clauses (which can even make `expansion.total` exceed the CodeSystem's total concept count).
- **Upstream code**: `tx/workers/expand.js:1081, 1156, 1207, 1333, 1386` (at `ed76351`)
- **Minimal reproducer**:
```bash
# 1) activeOnly ignored on count=0 (repro vs control count=1000)
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/iso","status":"active","compose":{"include":[{"system":"urn:iso:std:iso:4217"}]}}},{"name":"count","valueInteger":0},{"name":"activeOnly","valueBoolean":true}]}'

# 2) overlapping includes double-counted on count=0 (CS has 4 concepts; filter matches 2; whole system has 4)
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/dup","status":"active","compose":{"include":[{"system":"http://example.org/cs/t","filter":[{"property":"note","op":"exists","value":"true"}]},{"system":"http://example.org/cs/t"}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/t","version":"1.0","status":"active","content":"complete","property":[{"code":"note","type":"string"}],"concept":[{"code":"A","display":"A"},{"code":"A1","display":"A1","property":[{"code":"note","valueString":"1"}]},{"code":"A2","display":"A2","property":[{"code":"note","valueString":"2"}]},{"code":"B","display":"B"}]}},{"name":"count","valueInteger":0}]}'

# 3) excludeNotForUI ignored on count=0 (CS with 4 concepts where 1 has notSelectable=true: count=0 gives total=4 vs count=100 gives total=3)
```
- **Observed**: (1) `activeOnly=true` + `count=0` on ISO-4217 returns `total: 185` vs `count=1000` returning `total: 178`; (2) overlapping includes return `total: 6` (out of 4 concepts!) vs `count=100` returning `total: 4`; (3) `excludeNotForUI=true` + `count=0` returns `total: 4` vs `count=100` returning `total: 3`.
- **Expected**: `expansion.total` with `count=0` must match `expansion.total` with `count > 0` (`178`, `4`, `3`).

---

### A10. `$expand` `activeOnly=true` with a text `filter` returns inactive concepts `[ref: 030]`
- **What happens**: On a whole-system include with both `activeOnly=true` and a text `filter`, the `searchFilter` expansion branch omits the `activeOnly` check and emits inactive concepts.
- **Upstream code**: `tx/workers/expand.js:1383, 1538, 1844` (whole-system `searchFilter` branch at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro: activeOnly=true WITH filter="alpha"
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/act","status":"active","compose":{"include":[{"system":"http://example.org/cs/act"}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/act","version":"1.0","status":"active","content":"complete","property":[{"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"}],"concept":[{"code":"A1","display":"Alpha one"},{"code":"A2","display":"Alpha two","property":[{"code":"inactive","valueBoolean":true}]}]}},{"name":"activeOnly","valueBoolean":true},{"name":"filter","valueString":"alpha"}]}'

# Control: remove the "filter" parameter -> A2 is properly excluded.
```
- **Observed**: With `filter="alpha"`, HTTP `200` returns inactive concept `A2` (`"inactive": true`). Control without `filter` excludes `A2`.
- **Expected**: Inactive concept `A2` is excluded whenever `activeOnly=true`, with or without a text `filter`.

---

### A11. `$expand` `importValueSet` silently drops `contained` / `expansion-issue` warnings from imported ValueSets `[ref: 043]`
- **Repro status**: Observed in automated test runs against commit `dd79eac` and confirmed by source inspection; **not yet run live against `ed76351`**.
- **What happens**: When an imported ValueSet includes an unknown code, the inner `ValueSetExpander` attaches a contained `OperationOutcome` (`#oo1`, `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE`) referenced by `expansion.extension` (`http://hl7.org/fhir/StructureDefinition/expansion-issue`). `importValueSet` copies `parameter`, `contains`, and `property`, but never merges `contained` or `expansion-issue` extensions into the outer expansion.
- **Upstream code**: `tx/workers/expand.js:905-958` (`importValueSet` at `dd79eac`)
- **Minimal reproducer** *(constructed from the `dd79eac` observation; pending live run at `ed76351`)*:
```bash
# Control: direct expand of inner ValueSet containing unknown code NO_SUCH_CURRENCY
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/inner","status":"active","compose":{"include":[{"system":"urn:iso:std:iso:4217","concept":[{"code":"USD"},{"code":"NO_SUCH_CURRENCY"}]}]}}}]}'

# Repro: outer ValueSet importing inner ValueSet
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/outer","status":"active","compose":{"include":[{"valueSet":["http://example.org/vs/inner"]}]}}},{"name":"tx-resource","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/inner","status":"active","compose":{"include":[{"system":"urn:iso:std:iso:4217","concept":[{"code":"USD"},{"code":"NO_SUCH_CURRENCY"}]}]}}}]}'
```
- **Observed (at `dd79eac`)**: Direct expand returns `contained: [OperationOutcome#oo1]` (`VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE`) + `expansion.extension` `expansion-issue -> #oo1`. Imported expand returns HTTP `200` with valid codes only and **drops both `contained` and `expansion-issue` completely**.
- **Expected**: Propagate `expansion-issue` warnings (and their contained `OperationOutcome` issues) from imported ValueSets into the outer expansion.

---

### A12. Built-in providers drop supplement properties in `$lookup` (`$expand` & URI property `uri` observed at `dd79eac` only) `[ref: 022]`
- **Repro status**: **Reproduced live at `ed76351` for `$lookup`** on LOINC, SNOMED CT, and UCUM (contrasted against an inline `CodeSystem` control). **Not reproduced in the `ed76351` `$expand` probes**: the `$expand` test request (`property=localNote`) returned no properties even on the inline `CodeSystem` control, and the `urn:ietf:rfc:3986` `$expand` probe returned no `localNote` property; both the `$expand` omission and the `cs-uri.js` missing `expansion.property[].uri` behavior were observed only in automated test runs against commit `dd79eac`.
- **What happens**: Only the FHIR `CodeSystem` provider (`cs-cs.js`) merges supplement properties in `properties()` / `extendLookup()`. Built-in providers (LOINC, SNOMED CT, UCUM, etc.) inherit the base `CodeSystemProvider.properties()` returning `[]`, so supplement-defined properties are silently omitted in `$lookup` (even when explicitly requested with `property=localNote`). In earlier `dd79eac` runs, `$expand` showed the same omission on built-in providers and `cs-uri.js` (`urn:ietf:rfc:3986`) emitted the supplement property value in `$expand` while omitting the `uri` sub-element on `expansion.property`.
- **Upstream code**: `tx/cs/cs-api.js:132, 714` (`properties()`), `tx/cs/cs-loinc.js`, `tx/cs/cs-snomed.js`, `tx/cs/cs-ucum.js` (at `ed76351`); `tx/cs/cs-uri.js:104-121` (at `dd79eac`)
- **Minimal reproducer**:
```bash
# Live-reproduced at ed76351: $lookup on UCUM / LOINC / SNOMED CT with property=localNote
curl -s -X POST "$BASE/r4/CodeSystem/\$lookup" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://unitsofmeasure.org"},{"name":"code","valueCode":"mg"},{"name":"property","valueCode":"localNote"},{"name":"useSupplement","valueCanonical":"http://example.org/cs/ucum-supp"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/ucum-supp","version":"1.0","status":"active","content":"supplement","supplements":"http://unitsofmeasure.org","property":[{"code":"localNote","uri":"http://example.org/prop/localNote","type":"string"}],"concept":[{"code":"mg","property":[{"code":"localNote","valueString":"note from supplement"}]}]}}]}'
# (Same pattern reproduces live at ed76351 for http://loinc.org code 8867-4 and http://snomed.info/sct code 22298006; control on an inline FHIR CodeSystem returns property localNote="note from supplement".)

# Observed at dd79eac only (did NOT reproduce in the ed76351 probe, where even the inline CS control returned expansion.property: null):
# $expand on LOINC with property=localNote
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ls","status":"active","compose":{"include":[{"system":"http://loinc.org","concept":[{"code":"8867-4"}]}]}}},{"name":"useSupplement","valueCanonical":"http://example.org/cs/loinc-supp"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/loinc-supp","version":"1.0","status":"active","content":"supplement","supplements":"http://loinc.org","property":[{"code":"localNote","uri":"http://example.org/prop/localNote","type":"string"}],"concept":[{"code":"8867-4","property":[{"code":"localNote","valueString":"note from supplement"}]}]}},{"name":"property","valueCode":"localNote"}]}'
```
- **Observed**:
  - **Live at `ed76351`**: `$lookup` on LOINC (`8867-4`), SNOMED CT (`22298006`), and UCUM (`mg`) returns HTTP `200` with `property: []` (omitting `localNote`), whereas the same supplement on an inline FHIR `CodeSystem` returns `localNote = "note from supplement"`. In the `ed76351` `$expand` probes (`property=localNote`), neither LOINC, `urn:ietf:rfc:3986`, nor the inline `CodeSystem` control emitted `expansion.property` or `contains.property`.
  - **At `dd79eac` (earlier automated runs)**: `$expand` omitted supplement properties on built-in providers, and `urn:ietf:rfc:3986` emitted `localNote` while omitting `uri` (`http://example.org/prop/localNote`) on `expansion.property`.
- **Expected**: Supplement properties (and their `uri` definitions) are projected consistently across built-in and FHIR `CodeSystem` providers in `$lookup` (and `$expand` where supported).

---

### A13. `_displayFromSupplements` iterates an Array with `for...in` (dead designation loop) and skips language-less supplements `[ref: 034]`
- **Repro status**: **Reproduced live at `ed76351` via `$closure`** (both with and without top-level `language: "es"` on the supplement). Top-level `$lookup` `display` uses a different path (`designations()` / `_listSupplementDesignations()`) and returned the Spanish supplement designation in the `ed76351` test. Other `provider.display()` callers (such as `$lookup` `parent`/`child` `description` via `extendLookup`) hit `_displayFromSupplements` by code inspection only and were **not** reproduced live at `ed76351`.
- **What happens**: In `CodeSystemProvider._displayFromSupplements(code)`, line 552 iterates `for (const concept in concepts)` on an Array instead of `for...of`, so `concept` is `"0"`, `"1"`, ... and `concept.designation` is always `undefined`. Additionally, line 540 skips supplements with no top-level `language` even when their designations are language-tagged. Note: top-level `$lookup` `display` and `$expand` `contains[].display` go through `designations()` / `_listSupplementDesignations()` and work; callers of `provider.display()` hit this bug—confirmed live at `ed76351` in `$closure` (with other `provider.display()` callers such as `$lookup` `parent`/`child` `description` implicated by code inspection).
- **Upstream code**: `tx/cs/cs-api.js:533-572` (`_displayFromSupplements`, specifically lines 540 and 552 at `ed76351`)
- **Minimal reproducer**:
```bash
# Step 1: initialize closure table with CodeSystem + Spanish designation-only supplement
# (reproduces identically with or without top-level "language":"es" on the supplement)
curl -s -X POST "$BASE/r4/\$closure" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"name","valueString":"repro-034-lang"},{"name":"useSupplement","valueCanonical":"http://example.org/cs/hier-es"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/hier","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","concept":[{"code":"A","display":"Alpha","concept":[{"code":"A1","display":"Alpha one"}]}]}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/hier-es","version":"1.0","status":"active","language":"es","content":"supplement","supplements":"http://example.org/cs/hier","concept":[{"code":"A","designation":[{"language":"es","value":"Alfa (suplemento)"}]},{"code":"A1","designation":[{"language":"es","value":"Alfa uno (suplemento)"}]}]}}]}'

# Step 2: add concepts A and A1 with Accept-Language: es
curl -s -X POST "$BASE/r4/\$closure" -H "Content-Type: application/fhir+json" -H "Accept-Language: es" -d '{"resourceType":"Parameters","parameter":[{"name":"name","valueString":"repro-034-lang"},{"name":"concept","valueCoding":{"system":"http://example.org/cs/hier","code":"A"}},{"name":"concept","valueCoding":{"system":"http://example.org/cs/hier","code":"A1"}}]}'
```
- **Observed**: Step 2 returns HTTP `200` `ConceptMap` with English displays `"Alpha one"` / `"Alpha"` instead of `"Alfa uno (suplemento)"` / `"Alfa (suplemento)"` (both with top-level `"language": "es"` present and when omitted). By contrast, `$lookup` on `A1` with the same supplement returns `"Alfa uno (suplemento)"` for top-level `display`.
- **Expected**: Use `for (const concept of concepts)` and consult language-tagged supplement designations even when top-level `supplement.language` is omitted, returning Spanish displays in `$closure` (and any other `provider.display()` callers).

---

### A14. `$lookup` `parent`/`child` `description` ignores `displayLanguage` parameter `[ref: 006]`
- **What happens**: `cs-cs.js` `extendLookup` formats `parent` and `child` `description` via `this.display(...)`, which inspects `this.opContext.langs` (HTTP `Accept-Language`) rather than the `displayLanguage` operation parameter—so a single `$lookup` response returns German for top-level `display` and English for `parent.description`.
- **Upstream code**: `tx/cs/cs-cs.js:453-499, 1099-1167` (`display`, `extendLookup` at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro: displayLanguage=de parameter (no Accept-Language header)
curl -s -X POST "$BASE/r4/CodeSystem/\$lookup" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://example.org/cs/lang"},{"name":"code","valueCode":"A1"},{"name":"displayLanguage","valueCode":"de"},{"name":"property","valueCode":"parent"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/lang","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","concept":[{"code":"A","display":"Alpha","designation":[{"language":"de","value":"Alpha-DE"}],"concept":[{"code":"A1","display":"Alpha one","designation":[{"language":"de","value":"Alpha eins"}]}]}]}}]}'

# Control: omit displayLanguage parameter and pass -H "Accept-Language: de" -> returns description "Alpha-DE"
```
- **Observed**: With `displayLanguage=de`, top-level `display` is `"Alpha eins"`, while `parent` `description` is `"Alpha"` (English). With `Accept-Language: de`, both are German (`"Alpha eins"` / `"Alpha-DE"`).
- **Expected**: `parent`/`child` `description` honors `displayLanguage` consistently with top-level `display`.

---

### A15. UCUM parser accepts illegal double-solidus `mg//dL` with HTTP 200 `[ref: 042]`
- **Repro status**: Observed in automated test runs against commit `dd79eac` (`$subsumes`) and confirmed by source inspection (`_parseTerm`); **not yet run live against `ed76351`**.
- **What happens**: `ExpressionParser._parseTerm(lexer, first)` handles leading `/` via `else if (lexer.getType() === TokenType.SOLIDUS)` without guarding `first &&`, so consecutive slashes like `mg//dL` parse without error and validate/subsume as valid UCUM units.
- **Upstream code**: `tx/library/ucum-parsers.js:210-247` (`_parseTerm`, specifically line 218 at `dd79eac`)
- **Minimal reproducer** *(observed on `$subsumes` at `dd79eac`; `$validate-code` shares `_parseTerm`; pending live run at `ed76351`)*:
```bash
# Observed at dd79eac ($subsumes)
curl -s "$BASE/r4/CodeSystem/\$subsumes?system=http%3A%2F%2Funitsofmeasure.org&codeA=%2Fmin&codeB=mg%2F%2FdL"
# Same parser path ($validate-code)
curl -s "$BASE/r4/CodeSystem/\$validate-code?url=http%3A%2F%2Funitsofmeasure.org&code=mg%2F%2FdL"
# Controls: code=mg%2FdL -> result:true; code=mg%2Ffoo -> result:false ("The unit 'foo' is unknown at character 4")
```
- **Observed (at `dd79eac`)**: `$subsumes` returns HTTP `200` (`outcome: "not-subsumed"`) instead of rejecting `mg//dL` as invalid (and by code inspection of `_parseTerm`, `$validate-code` parses via the same routine).
- **Expected**: Reject illegal double-solidus `mg//dL` (`result: false` on `$validate-code`; 4xx invalid code on `$subsumes`).

---

### A16. VCL parser issues (`urn:` URIs, dropped `(system)`, leaked nested exclusion; `,` and `(*)` lowering observed) `[ref: 041]`
- **Repro status**: All five behaviors (`041a–e`) reproduced live at `ed76351`. `041a`, `041b`, and `041e` are established defects; `041c` and `041d` are recorded as observed pending confirmation against the VCL specification.
- **What happens**: Three clear defects in `vcl/vcl-parser.js` plus two lowering behaviors observed live to confirm against the VCL spec:
  1. **`urn:` URIs rejected** (`041a`): `isUriChar` omits `:`, so `(urn:iso:std:iso:4217)USD` fails with `HTTP 400` (`Unexpected character: : at position 8`).
  2. **`(system)` silently dropped before bracketed filter** (`041b`): `(G)(concept<<male)` emits `include: [{filter: [...]}]` with no `system` (control `(G)concept<<male` keeps `system`).
  3. **Nested `(a - b)` exclusion inside `;` leaks to top-level `compose.exclude`** (`041e`): `(G)(male;female);((G)(*) - (G)male)` places `male` into top-level `compose.exclude`, stripping `male` from the first union branch as well (and drops `system` on `(G)(*)` per `041b`).
  4. *Observed, pending VCL spec check*:
     - **Cross-system `,` conjunction lowered to union** (`041d`): `(G|4.0.1)*,^http://terminology.hl7.org/ValueSet/Languages` emits two separate `compose.include` entries (which FHIR defines as a union, not conjunction/intersection).
     - **Wildcard lowering** (`041c`): `(G|4.0.1)(*)` and `(G|4.0.1)*` lower to `filter: [{property: "concept", op: "exists", value: "true"}]` rather than a plain whole-system include.
- **Upstream code**: `vcl/vcl-parser.js:99, 122` (`isUriChar`), `457-505, 641-660, 725-775` (`parseSubExpr`, `parseExclusion` at `ed76351`)
- **Minimal reproducer** *(where `G = http://hl7.org/fhir/administrative-gender`)*:
```bash
# 041a: urn: URI
curl -s "$BASE/VCL?vcl=%28urn%3Aiso%3Astd%3Aiso%3A4217%29USD"
# 041b: (system) dropped before bracketed filter (vs control without parens around filter)
curl -s "$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28concept%3C%3Cmale%29"
curl -s "$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29concept%3C%3Cmale"
# 041d: comma conjunction across system + ValueSet
curl -s "$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%7C4.0.1%29%2A%2C%5Ehttp%3A%2F%2Fterminology.hl7.org%2FValueSet%2FLanguages"
# 041e: nested exclusion inside union
curl -s "$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%3Bfemale%29%3B%28%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28%2A%29%20-%20%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29male%29"
```
- **Observed**: `041a` → `400 {"error":"Invalid VCL expression syntax"}`; `041b` → `{"include":[{"filter":[...]}]}` (missing `system`, whereas control has `system`); `041d` → two `include` clauses (union); `041e` → top-level `"exclude":[{"system":G,"concept":[{"code":"male"}]}]`.
- **Expected**: Accept `urn:` URIs, preserve `(system)` on bracketed sub-expressions, do not silently turn `,` conjunction into a union, and do not hoist branch-local `-` exclusions to global `compose.exclude`.

---

## Tier B — Smaller Bugs, Edge Cases & Spec/Design Calls

### B1. Wrong primitive `value[x]` types crash with HTTP 500 or emit invalid JSON (`valueCode: 42`) `[ref: 016]`
- **What happens**: `getStringParam` calls `getValuePrimitive`, returning whatever `value*` primitive is present with its raw JS type. Sending `url` as `valueInteger` crashes with a `TypeError`; sending `code` as `valueInteger` echoes a JSON number in `valueCode`.
- **Upstream code**: `tx/workers/worker.js:1093-1097` (`getStringParam` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueInteger":123}]}'
curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"code","valueInteger":42}]}'
```
- **Observed**: (1) HTTP `500` (`url.startsWith is not a function`); (2) HTTP `200` containing `{"name":"code","valueCode":42}`.
- **Expected**: HTTP `400` `OperationOutcome` (`invalid`) for wrong parameter primitive types.

---

### B2. `seeVersionRule` accepts malformed `url|` / `|version` and returns HTTP 500 when `|` is absent `[ref: 038]`
- **What happens**: `seeVersionRule` checks only `sl.length === 2` (accepting empty URL or empty version), and throws a plain `new Error(...)` when `|` is absent instead of a 400 `Issue`.
- **Upstream code**: `tx/params.js:570-577` (`seeVersionRule` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"force-system-version","valueCanonical":"http://loinc.org|"}]}'
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"check-system-version","valueCanonical":"|2.83"}]}'
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"force-system-version","valueCanonical":"http://loinc.org"}]}'
```
- **Observed**: `http://loinc.org|` and `|2.83` return HTTP `200`; `http://loinc.org` (no `|`) returns HTTP `500` (`Unable to understand override system version "http://loinc.org"`).
- **Expected**: HTTP `400` `OperationOutcome` for all three malformed version rules.

---

### B3. `$batch-validate-code` ignores top-level `cache-id` parameter `[ref: 015]`
- **What happens**: `frontLoadBatch` checks only `this.opContext.cacheId` (populated from the `X-Cache-Id` HTTP header) and ignores a top-level `cache-id` parameter in the `Parameters` body—so `tx-resource` entries are never cached and a bogus `cache-id` is never rejected.
- **Upstream code**: `tx/workers/batch-validate.js:217-231` (`frontLoadBatch` at `ed76351`; compare `worker.js` which checks body parameter first)
- **Minimal reproducer**:
```bash
# Repro: never-issued cache-id in body parameter is silently ignored on $batch-validate-code
curl -s -X POST "$BASE/r4/CodeSystem/\$batch-validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"cache-id","valueId":"never-issued-id"},{"name":"url","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"validation","resource":{"resourceType":"Parameters","parameter":[{"name":"code","valueCode":"male"}]}}]}'

# Control: same never-issued cache-id in body on $validate-code returns HTTP 404 ("The cache 'never-issued-id' was never issued by this server...")
curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"cache-id","valueId":"never-issued-id"},{"name":"url","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"code","valueCode":"male"}]}'
```
- **Observed**: `$batch-validate-code` returns HTTP `200` (and with a real `$cache-control` ID, fails to store `tx-resource` in the cache unless sent via `X-Cache-Id`). Control `$validate-code` returns HTTP `404`.
- **Expected**: Read top-level `cache-id` body parameter consistently with `X-Cache-Id` and all other terminology operations.

---

### B4. Duplicate `valueset-unclosed` extension emitted per fragment include `[ref: 002]`
- **What happens**: `checkSource` appends `valueset-unclosed` (defined with cardinality `0..1` in FHIR R4) and `valueset-unclosed-reason` on every fragment compose clause without checking whether the extension is already present.
- **Upstream code**: `tx/workers/expand.js:1055-1060` (`checkSource` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/frag","status":"active","compose":{"include":[{"system":"http://example.org/cs/frag","concept":[{"code":"A"}]},{"system":"http://example.org/cs/frag","concept":[{"code":"B"}]}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/frag","version":"1.0","status":"active","content":"fragment","concept":[{"code":"A","display":"A"},{"code":"B","display":"B"}]}}]}'
```
- **Observed**: HTTP `200`; `expansion.extension` contains two `valueset-unclosed` and two `valueset-unclosed-reason` entries.
- **Expected**: Emit `valueset-unclosed` at most once on `expansion`.

---

### B5. BCP-13 MIME parser accepts empty parameter names (`text/plain; =v`) and splits inside quoted strings (`foo="a;b"`) `[ref: 019/035]`
- **What happens**: `#parseMimeType` and `#normalize` split parameters with a naive `code.split(';')` and do not validate parameter names. This (1) accepts empty parameter names like `text/plain; =v` (violating RFC 6838 §4.3 / RFC 2045) and (2) splits inside quoted parameter values containing `;`, producing corrupted `normalized-code` with unbalanced quotes.
- **Upstream code**: `tx/cs/cs-mimetypes.js:170-239` (`#normalize`, `#parseMimeType`, specifically `split(';')` at lines 174 and 206 at `ed76351`)
- **Minimal reproducer**:
```bash
# Empty parameter name
curl -s "$BASE/r4/CodeSystem/\$validate-code?url=urn:ietf:bcp:13&code=text/plain%3B%20%3Dv"
# Semicolon inside quoted string
curl -s "$BASE/r4/CodeSystem/\$validate-code?url=urn:ietf:bcp:13&code=text/plain%3B%20charset%3D%22utf-8%22%3B%20foo%3D%22a%3Bb%22"
```
- **Observed**: (1) `result: true`, `code: "text/plain; =v"`; (2) `result: true`, corrupted `normalized-code: "text/plain; b\"; charset=\"utf-8\"; foo=\"a"`.
- **Expected**: (1) `result: false` for empty parameter name; (2) preserve quoted parameter values intact when splitting/normalizing.

---

### B6. SNOMED ECL reverse `Is-a` refinement (`* : R 116680003 = X`) matches nothing `[ref: 010]`
- **What happens**: `_conceptRelRecords` strips `isAIndex` rows when traversing inbound (`R`) relationships, while keeping them on outbound relationships. Per the SNOMED ECL spec (`reverseFlag`, ECL 7.3), `116680003 |Is a|` is a child of `246061005 |Attribute|` and works in both directions.
- **Upstream code**: `tx/cs/cs-snomed.js:2804-2828` (`_conceptRelRecords`, line 2824 at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro: reverse Is-a of 22298006 (Myocardial infarction)
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"* : R 116680003 = 22298006"}]}]}}},{"name":"count","valueInteger":5}]}'

# Control: ">! 22298006" returns 2 direct parents (251061000, 414545008); forward "* : 116680003 = 414795007" returns 18 children.
```
- **Observed**: HTTP `200`, `total: 0`, `contains: []`.
- **Expected**: Returns the 2 direct parents of `22298006` (`251061000`, `414545008`), matching `>! 22298006` and the forward `116680003` behavior.

---

### B7. SNOMED ECL: unspaced dotted attribute (`A.B`) rejected; unparenthesized chained `MINUS` accepted `[ref: 039]`
- **What happens**: (1) `readNumber()` greedily lexes digits + `.` + digits as `DECIMAL`, rejecting valid unspaced dotted attribute syntax `<<125605004.363698007` (SNOMED ECL ABNF makes whitespace around `.` optional, and numeric literals require `#`). (2) `parseCompoundExpressionConstraint` loops over repeated `MINUS` without parentheses, accepting `A MINUS B MINUS C` even though SNOMED ECL restricts `exclusionExpressionConstraint` to a single binary `MINUS` without brackets.
- **Upstream code**: `tx/sct/ecl.js:199, 424-435` (`readNumber`), `559-585` (`parseCompoundExpressionConstraint`, line 574 at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro 1: unspaced dotted attribute (control: add spaces around "." -> HTTP 200, total=1043)
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<<125605004.363698007"}]}]}}},{"name":"count","valueInteger":5}]}'

# Repro 2: chained unparenthesized MINUS
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<<125605004 MINUS <<71620000 MINUS <<263225007"}]}]}}},{"name":"count","valueInteger":5}]}'
```
- **Observed**: (1) HTTP `400` (`Current token: DECIMAL(125605004.363698007)`); (2) HTTP `200` (`total: 2664`).
- **Expected**: (1) Accept unspaced `<<125605004.363698007` (HTTP `200`); (2) reject unparenthesized chained `MINUS` (or confirm intentional leniency).

---

### B8. Simple SNOMED expressions with `<<<`/`===` or `|term|` skip normalization `[ref: 013]`
- **What happens**: `SnomedExpression.isSimple()` ignores definition-status prefixes (`<<<`, `===`) and display terms (`|...|`), so single-concept expressions carrying them bypass normalization and emit no `normalized-code` (nor `CODE_NOT_IN_NORMAL_FORM`).
- **Upstream code**: `tx/sct/expressions.js:317-328` (`isSimple`), `tx/cs/cs-snomed.js:129-130, 3325-3329` (at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro: term on simple concept
curl -s "$BASE/r4/CodeSystem/\$validate-code?url=http%3A//snomed.info/sct&code=73211009%7CDiabetes%20mellitus%7C"
# Repro: definition-status prefix on simple concept
curl -s "$BASE/r4/CodeSystem/\$validate-code?url=http%3A//snomed.info/sct&code=%3C%3C%3C73211009"
# Control: refined expression with terms emits normalized-code="64572001:{363698007=39057004}"
curl -s "$BASE/r4/CodeSystem/\$validate-code?url=http%3A//snomed.info/sct&code=64572001%7CDisease%7C%3A%7B363698007%7CFinding%20site%7C%3D39057004%7D"
```
- **Observed**: Both `73211009|Diabetes mellitus|` and `<<<73211009` return `result: true` with no `normalized-code`.
- **Expected**: Compute normal form and emit `normalized-code` (preserving definition-status semantics for `<<<`, which denotes subtype/primitive rather than equivalence to bare `73211009`).

---

### B9. SNOMED post-coordinated expression `$lookup` ignores requested `property` filter for refinement attributes `[ref: 031]`
- **What happens**: In `SnomedServices.extendLookup`, refinement attributes on a `SnomedExpressionContext` are appended unconditionally without checking whether the caller's `property` parameter requested them.
- **Upstream code**: `tx/cs/cs-snomed.js:3845-3855` (`extendLookup` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/CodeSystem/\$lookup" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"64572001:{363698007=39057004}"},{"name":"property","valueCode":"normalForm"}]}'
```
- **Observed**: HTTP `200`; returns both `property` `normalForm` AND unrequested `property` `363698007` (`39057004`).
- **Expected**: Only return properties matching the requested `property` list (`normalForm`).

---

### B10. `$validate-code` on displayless synonym-only concept prints `"Valid display is one of 0 choices:  (for the language(s) '--')"` `[ref: 044]`
- **Repro status**: Observed in automated test runs against commit `dd79eac` and confirmed by source inspection; **not yet run live against `ed76351`**.
- **What happens**: When a concept has no `display` and only a `Synonym` designation, `displayCount(..., displayOnly=true)` is `0`, so `validate.js` downgrades severity to `warning` (`result: true`), recounts with `displayOnly=false` (`1`), then enters the `else` branch and formats the message with `presentCount(..., displayOnly=true)` (`0`) and `present(..., displayOnly=true)` (`""`), producing a garbled empty-choices message.
- **Upstream code**: `tx/workers/validate.js:1648-1687` (specifically lines 1651-1654 vs 1684-1686 at `dd79eac`)
- **Minimal reproducer** *(constructed from the `dd79eac` observation; pending live run at `ed76351`)*:
```bash
# Repro: concept SYN has no base display, only a SNOMED Synonym designation
curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cs/syn"},{"name":"code","valueCode":"SYN"},{"name":"display","valueString":"Wrong"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/syn","version":"1.0","status":"active","content":"complete","concept":[{"code":"SYN","designation":[{"language":"de","use":{"system":"http://snomed.info/sct","code":"900000000000013009"},"value":"Deutsches Synonym"}]}]}}]}'

# Control: adding "display":"Primary Display" to the concept yields result=false and "Valid display is 'Primary Display' (for the language(s) '--')".
```
- **Observed (at `dd79eac`)**: HTTP `200`, `result: true` (`warning`), message: `"Wrong Display Name 'Wrong' for http://example.org/cs/syn#SYN. Valid display is one of 0 choices:  (for the language(s) '--')"`.
- **Expected**: Use the same `displayOnly` flag consistently when formatting the valid-display list (showing `'Deutsches Synonym' (de)` rather than `0 choices: `).

---

### B11. Wrong-display message omits `designation-usage#display` designations from valid display choices `[ref: 012]`
- **What happens**: `DesignationUse.DISPLAY` uses `hl7TermMaintInfra#preferredForLanguage` with `designation-usage#display` commented out. Sending a `designation-usage#display` value is accepted as valid, but when a wrong display is sent, that designation is omitted from the reported valid choices.
- **Upstream code**: `tx/library/designations.js:194-198, 452-505` (`DesignationUse.DISPLAY`, `isDisplay` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cs/du"},{"name":"code","valueCode":"B"},{"name":"display","valueString":"Wrong"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/du","version":"1.0","status":"active","content":"complete","concept":[{"code":"B","display":"Beta","designation":[{"use":{"system":"http://terminology.hl7.org/CodeSystem/designation-usage","code":"display"},"value":"Beta alt"}]}]}}]}'
```
- **Observed**: `"Wrong Display Name 'Wrong' for http://example.org/cs/du#B. Valid display is 'Beta' (for the language(s) '--')"` (omits `'Beta alt'`, even though sending `display: "Beta alt"` returns `result: true`).
- **Expected**: List `'Beta alt'` among the valid display choices (303 core R4 resources use `designation-usage#display`).

---

### B12. `listVersions` advertises rejected `example` / `not-present` CodeSystem versions as "Valid versions" `[ref: 003]`
- **What happens**: `findCodeSystem` refuses a `tx-resource` CodeSystem with `content: "example"` or `"not-present"` for expansion, then `listVersions` (which filters out only supplements) prints that same version under `Valid versions:`.
- **Upstream code**: `tx/workers/worker.js:177-216, 267-289` (`findCodeSystem`, `listVersions` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ex","status":"active","compose":{"include":[{"system":"http://example.org/cs/ex","version":"2026-01"}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/ex","version":"2026-01","status":"active","content":"example","concept":[{"code":"A","display":"A"}]}}]}'
```
- **Observed**: HTTP `422`: `"A definition for CodeSystem 'http://example.org/cs/ex' version '2026-01' could not be found, so the value set cannot be expanded. Valid versions: 2026-01"`.
- **Expected**: Do not list an unexpandable `example`/`not-present` version as a valid version (`No versions of this code system are known`).

---

### B13. Versionless fragment CodeSystem prints `version 'null'` in unknown-code warning `[ref: 032]`
- **What happens**: Four call sites in `validate.js` pass `cs.version()` (which is `null` when a fragment CodeSystem omits `version`) directly into the `UNKNOWN_CODE_IN_FRAGMENT` template, which unconditionally prints `version '{2}'`.
- **Upstream code**: `tx/workers/validate.js:633, 731, 1307, 1850` (at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cs/frag"},{"name":"code","valueCode":"NOPE"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/frag","status":"active","content":"fragment","concept":[{"code":"A","display":"A"}]}}]}'
```
- **Observed**: HTTP `200` warning: `"Unknown Code 'NOPE' in the CodeSystem 'http://example.org/cs/frag' version 'null' - note that the code system is labeled as a fragment..."`.
- **Expected**: Omit `version '...'` when the CodeSystem has no `version`.

---

### B14. UCUM wrong-display message for `"1"` duplicates `'1' (en) or '1' (en)` `[ref: 033]`
- **What happens**: `UcumServices.designations()` adds both the code `"1"` and its analysis (`"1"`) without checking equality, causing wrong-display messages to list `'1' (en)` twice.
- **Upstream code**: `tx/cs/cs-ucum.js:183` (`designations` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://unitsofmeasure.org"},{"name":"code","valueCode":"1"},{"name":"display","valueString":"milligram"}]}'
```
- **Observed**: `"Wrong Display Name 'milligram' for http://unitsofmeasure.org#1. Valid display is one of 2 choices: '1' (en) or '1' (en) (for the language(s) '--')"`.
- **Expected**: Deduplicate identical displays (`Valid display is '1' (en)`).

---

### B15. Imported ValueSet rows lose `contains[].version` when outer ValueSet mixes versions `[ref: 009]`
- **What happens**: `doingVersion` is tracked per `ValueSetExpander` instance. When an outer ValueSet mixes two versions of SNOMED (turning `doingVersion` on) and imports a second ValueSet, rows from the inner ValueSet are expanded without `version` while direct includes carry `version`.
- **Upstream code**: `tx/workers/expand.js:238, 936-958, 1007-1033` (`doingVersion` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/mix","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","version":"http://snomed.info/sct/900000000000207008/version/20260701","concept":[{"code":"22298006"}]},{"system":"http://snomed.info/sct","version":"http://snomed.info/sct/731000124108/version/20250901","concept":[{"code":"73211009"}]},{"valueSet":["http://hl7.org/fhir/ValueSet/administrative-gender"]}]}}}]}'
```
- **Observed**: SNOMED rows carry `version`; imported `administrative-gender` rows omit `version` (control with direct include emits `"version": "4.0.1"` on `administrative-gender` rows too).
- **Expected**: Consistent `contains[].version` emission across direct and imported includes (cosmetic).

---

### B16. *(Spec reading)* `$subsumes` and `$closure` ignore `CodeSystem.hierarchyMeaning` `[ref: 004]`
- **Repro status**: Reproduced live at `ed76351` for `$subsumes` (`part-of` and `grouped-by`); `$closure` (`ancestorsOf`) noted from source inspection.
- **What happens**: `subsumesTest` and `ancestorsOf` derive subsumption purely from concept nesting regardless of whether `hierarchyMeaning` is `is-a`, `part-of`, or `grouped-by`.
- **Upstream code**: `tx/cs/cs-cs.js:961-1035` (`subsumesTest`, `ancestorsOf` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/CodeSystem/\$subsumes" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://example.org/cs/part"},{"name":"codeA","valueCode":"A"},{"name":"codeB","valueCode":"A1"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/part","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"part-of","concept":[{"code":"A","display":"A","concept":[{"code":"A1","display":"A1"}]}]}}]}'
```
- **Observed**: HTTP `200`, `outcome: "subsumes"` for both `hierarchyMeaning: "part-of"` and `"grouped-by"`.
- **Expected**: *Spec call*: `$subsumes` references "the semantics of subsumption in the underlying code system (see `hierarchyMeaning`)" without prescribing exact outcomes for `part-of` / `grouped-by`. Confirm whether nesting-only behavior is intended.

---

### B17. *(Feature request)* `concept generalizes` filter operator not implemented for FHIR `CodeSystem` resources `[ref: 024]`
- **What happens**: `FhirCodeSystemProvider.doesFilter` supports `is-a`, `descendent-of`, `is-not-a`, `child-of`, `descendent-leaf`, and `exists`, but omits the standard FHIR `generalizes` operator.
- **Upstream code**: `tx/cs/cs-cs.js:1197` (`doesFilter` at `ed76351`)
- **Minimal reproducer**:
```bash
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/gen","status":"active","compose":{"include":[{"system":"http://example.org/cs/gen","filter":[{"property":"concept","op":"generalizes","value":"A1"}]}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/gen","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","concept":[{"code":"A","display":"A","concept":[{"code":"A1","display":"A1"}]}]}}]}'
```
- **Observed**: HTTP `422` (`The filter "concept generalizes A1" is not understood or supported`).
- **Expected**: *Feature request*: support `concept generalizes` (returning `A` and `A1`).

---

### B18. *(Possibly intentional)* `child exists` filter overwritten when CodeSystem declares a `child` property `[ref: 037]`
- **What happens**: In `cs-cs.js`, `if (prop === 'child' && op === 'exists')` sets `results` from nested `concept.concept` children, and is followed by a separate `if (propertyDef)` (no `else`) that overwrites `results` via `_handlePropertyFilter` whenever the CodeSystem declares `property: [{code: "child", ...}]`. As a result, `child exists false` returns non-leaf parent concepts that only have nested children.
- **Upstream code**: `tx/cs/cs-cs.js:1501-1512` (at `ed76351`)
- **Minimal reproducer**:
```bash
# Repro: CodeSystem declares property code "child" (uri concept-properties#child) while nesting A1 under A
curl -s -X POST "$BASE/r4/ValueSet/\$expand" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ch","status":"active","compose":{"include":[{"system":"http://example.org/cs/ch","filter":[{"property":"child","op":"exists","value":"false"}]}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/ch","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","property":[{"code":"child","uri":"http://hl7.org/fhir/concept-properties#child","type":"code"}],"concept":[{"code":"A","display":"A","concept":[{"code":"A1","display":"A1"}]},{"code":"B","display":"B"}]}}]}'

# Control: remove the "property" declaration -> returns leaves ["A1", "B"] only.
```
- **Observed**: Returns `["A", "B"]` (includes parent `A`, excludes leaf `A1` if nested) instead of `["A1", "B"]`.
- **Expected**: *Design call*: a nearby comment notes a CodeSystem's declared property takes precedence over built-in properties, though declaring standard `http://hl7.org/fhir/concept-properties#child` silently breaking `child exists false` looks like a missing `else if`.

---

*Omitted from triage (marginal / already known): sessionless circular `valueSet`→`tx-resource` import returning `422 not-found` rather than circular-reference `[ref: 018]`, and SNOMED `expressions=false` as a sole filter expanding to `0` codes (already noted as a known limitation in upstream tests) `[ref: 021]`.*
