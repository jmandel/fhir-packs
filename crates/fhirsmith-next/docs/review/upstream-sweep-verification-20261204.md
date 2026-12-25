# Task 208: do upstream FHIRsmith's fixes for A1–A16 / B1–B18 hold? (origin/main fdc241a0)

## Setup (ran)
- Worktree `task208/js` = origin/main fdc241a0, `npm ci`, Node v24.16.0.
- Server: `bin/start_js.py r4|r5 PORT DATADIR`. It uses the same data as the task193 repro harness: LOINC 2.83 (`loinc!:Loinc_2.83f.db`), SNOMED CT Intl 20260701 (default) and US 20250901, OMOP fixture `omop_v20250227.db` (version 20240716, copied), UCUM, internal providers, R4 core 4.0.1 / R5 core 5.0.0, and THO 7.5.0. VCL and `$closure` are enabled. Loopback-only preloads; 127.0.0.1; `HOME` set inside the data dir, so nothing goes under `~/.fhir`.
- One server at a time, under `flock heavy.lock`, stopped by PID. `offline-core.cjs` needed a path change (`library/fhir/package-manager.js`); my copy is in `bin/`.
- Stale caches: the copied packages carried `.conceptmaps-2.db` / `.valuesets-2.db` caches from Nov 7/16. The first R4 run used them, and A3 looked not fixed. I deleted them (kept in `stale-caches/`) and re-ran everything. See N1.
- Repro scripts: `bin193/` holds the task193 cases1/cases2/stateful (port from env P4/P5) plus my new `cases3.py`, `a13.py`, `a13b.py`; Part 2 is `bin/part2.py`. Every request and response: `out/<set>/<id>.json`. Copy-pasteable curls: `out/index.json`, bodies in `requests/<id>.json`. Logs: `logs/`.
- "Before" = the ed76351 answers recorded in `fhirsmith-next/docs/review/task193-repros` (read, not re-run). Upstream's jest files were not run; every verdict comes from live requests.

`$BASE` = `http://127.0.0.1:PORT`. A curl written `-d @requests/ID.json` takes its body file from `task208/requests/`.

## Verdict table
| Item | Verdict | Evidence (ran unless marked) |
|---|---|---|
| A1 | FIXED | GET type-level `$compare` 200 `same` (was 500); instance GET 200; missing otherUrl 400 |
| A2 | FIXED | lang `notalang`, mime `registered=maybe`, SNOMED `inactive=maybe` → 422 (were 500) |
| A3 | FIXED (caveat N1) | ConceptMap/102 keeps 93/93 `product` (was 86); still 86 while the old cache was present |
| A4 | FIXED | R5 product = `attribute` + `value`(child-dose) |
| A5 | FIXED | 422 modifier extension not understood (was 200) |
| A6 | FIXED | R5 `$expand` and R4 `$lookup` use `valueDateTime` (N2: suite expectation not checked) |
| A7 | FIXED | 404 `not-found` / tx-issue-type `not-found` |
| A8 | FIXED | count, filter, activeOnly and offset applied; mismatched displayLanguage refused with 422 |
| A9 | FIXED | totals 178 (was 185), 4 (was 6), 3 (was 4); count=0 still fast |
| A10 | FIXED | `[A, A1]`, inactive A2 excluded |
| A11 | FIXED | an imported expansion carries `#oo1` + `expansion-issue` |
| A12 | FIXED | `$lookup` LOINC/SNOMED/UCUM return localNote; `$expand` LOINC/URI carry the property and its `uri` |
| A13 | **PARTLY** | `$lookup` parent description uses the supplement; **`$closure` still English** |
| A14 | FIXED | parent description `Alpha-DE` with displayLanguage=de |
| A15 | FIXED | `mg//dL` → `$validate-code` false, `$subsumes` 404 |
| A16 | FIXED | all five VCL cases correct; nested exclusion goes through an implicit VCL value set |
| B1 | **PARTLY** | top-level wrong types → 400; **`valueCoding.code: 42` / CodeableConcept `code: 42` → 200, echoed as a JSON number** |
| B2 | FIXED | all three malformed rules → 400 |
| B3 | CHANGED (defensible) | `cache-id` parameter refused 400 everywhere; X-Cache-Id works and an unknown id → 404 on batch |
| B4 | FIXED | one unclosed + one reason |
| B5 | FIXED | `=v` invalid (grammar issue); quoted `;` preserved in normalized-code |
| B6 | FIXED | reverse Is-a → 2 parents (was 0) |
| B7 | FIXED | dotted unspaced accepted (1043); chained MINUS refused 400; `#` decimals still parse |
| B8 | FIXED (`<<<` by design) | `|term|`/`===` → normalized 73211009; `<<<73211009` normal form keeps `<<<`, so equals input, so omitted |
| B9 | FIXED | only `normalForm` |
| B10 | FIXED (now error) | "There is no known display … only the designation 'Deutsches Synonym' (de)", result=false |
| B11 | FIXED | 'Beta' or 'Beta alt' |
| B12 | CHANGED (defensible) | still listed, annotated "(known, but its content is example, so it can't be used)" |
| B13 | FIXED | no `version 'null'` |
| B14 | FIXED | '1' (en) once |
| B15 | FIXED | imported rows have version 4.0.1 |
| B16 | CHANGED (defensible) | part-of/grouped-by `$subsumes` → 422 SUBSUMPTION_CS_HIERARCHY_MEANING |
| B17 | FIXED | generalizes → A1, A |
| B18 | FIXED | `[A1, A2, B]` (was `[A, B]`) |

Not fixed / partly fixed: A13 (`$closure`), B1 (numeric `code` inside Coding/CodeableConcept). New problems: N1 (stale caches undo A3 after an upgrade), N2 (A6 versus the tx-ecosystem expectation; not run).

## Per-item detail
(`$BASE/r4` unless marked. Bodies are in `requests/<id>.json`. Full answers are in `out/`.)

- **A1** `curl -s "$BASE/r4/ValueSet/\$compare?thisUrl=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender&otherUrl=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender"`
  - Before (doc): 500 "params must be provided".
  - Now: 200 `result=same`, "The value sets …|4.0.1 and …|4.0.1 contain the same codes".
  - Instance `GET /r4/ValueSet/core-administrative-gender/$compare?otherUrl=…` → 200 same. No otherUrl → 400 "Must provide either a otherValueSet resource or a otherUrl parameter". Unknown otherUrl → 404.
- **A2** `requests/020-lang|020-mime|020-sct.json`. Before: 500. Now: 422 "…'notalang' is not (not a registered language subtag)", "…'registered' must be either 'true' or 'false', not 'maybe'", "…'inactive' must be either 'true' or 'false', not 'maybe'". Other probes found no 500: bad ECL concept ids, field selection, bad dialect alias → 400; `language in …` → 422.
- **A3** `curl -s "$BASE/r4/ConceptMap?url=http%3A%2F%2Fhl7.org%2Ffhir%2FConceptMap%2F102"`
  - Source: 273 targets, 93 with product.
  - With the 2026-11-16 cache: 86. The 7 lost are unmatched codeless targets (BCYST, CLIPP, CSITE…).
  - Cache deleted: 93.
  - Read: `tx/xversion/xv-conceptmap.js:156-162` carries the products on the noMap element as extensions; `:286-300` restores them. A node round-trip `conceptMapToR5` → `conceptMapFromR5` gives 93/93.
- **A4** (r5) `requests/028.json` on `/r5/ConceptMap/$translate`. Before: `part:[{"name":"element"},{"name":"concept","valueCoding":{}}]`. Now: `part:[{"name":"attribute","valueUri":"http://example.org/attr/out"},{"name":"value","valueCode":"child-dose"}]`.
- **A5** `requests/036.json`. Before: 200 result=true. Now: 422 "The concept map http://example.org/cm/mod|1.0 can't be processed: ConceptMap has a modifier extension that isn't understood (http://example.org/ext/unknown-modifier)".
- **A6** (r5) `requests/007.json` (OMOP 3000483, property=*). Before: `valueDate`. Now: `{"code":"valid-start-date","valueDateTime":"1970-01-01"}`. R4 `$lookup` 40485492 also gives valueDateTime.
- **A7** `curl -s "$BASE/r4/CodeSystem/no-such-id/\$subsumes?codeA=male&codeB=female"`. Before: `"not found"`, invalid-data. Now: 404 `"not-found"`, tx-issue-type not-found.
- **A8** `requests/001-count|001-filter|001-active.json`. Before: all returned the stored 3 codes, with the stored identifier and timestamp. Now:
  - count=1 → [male], expansion.parameter count=1.
  - filter=fem → [female].
  - activeOnly → [male, female].
  - New probes: offset=1&count=1 → [female], total 3. count=0+activeOnly → total 2. displayLanguage=de → 422 "…stored expansion made with displayLanguage = '(none: the default, en)', but this request has displayLanguage = 'de', so the stored expansion can't be used".
- **A9**
  - `requests/008-count0.json` → 178 (was 185; count=1000 gives 178).
  - `023-count0` → 4 (was 6).
  - `029-count0` → 3 (was 4).
  - Speed (r5): whole LOINC count=0 → 257266 in 5 ms; with activeOnly 255042 in 7 ms (difference 2224 = DISCOURAGED, matching tx-ecosystem `loinc-expand-status-total`). Whole SNOMED: 534402 in 3 ms; with activeOnly 383345 in 58 ms.
- **A10** `requests/030.json`. Before: [A, A1, A2(inactive)]. Now: [A, A1].
- **A11** `requests/043-direct.json` vs `043-import.json`. Both now: total 1 [USD], `contained OperationOutcome#oo1` "The value set includes the code 'NO_SUCH_CURRENCY', which is not in the code system 'urn:iso:std:iso:4217', so it is not in the expansion", `expansion.extension expansion-issue`. Before (doc, dd79eac): the import dropped both.
- **A12**
  - `$lookup` (`requests/022-loinc|022-sct|022-ucum.json`): before `property=[]`, now `localNote = "note from supplement"`.
  - `$expand` (`022-exp-loinc`, `022-exp-uri`): R4 carries `extension-ValueSet.expansion.property` (code localNote, `uri http://example.org/prop/localNote`) and `…contains.property` with the value.
  - Correction to our doc: it said the `$expand` part did not reproduce at ed76351. That was an observer error (it read `expansion.property`, which R4 doesn't have). The saved ed76351 responses show LOINC had no property extension, and the URI one lacked `uri`. Both are fixed now.
- **A13** Code (read): `tx/cs/cs-api.js:576-613` now uses `for…of`, and a language-less designation takes its supplement's language.
  - `$lookup` (`bin193/a13.py`, `out/a13.json`): A1 with property=parent, useSupplement, a supplement with es designations on A and A1, displayLanguage=es → display "Alfa uno (suplemento)", parent description "Alfa (suplemento)". FIXED.
  - **`$closure` still fails** (`bin193/a13b.py`, `out/a13b.json`):
    - Step 1: POST `/r4/$closure` with name, tx-resource demo CS, tx-resource supplement, useSupplement → 200.
    - Step 2: POST `/r4/$closure` with name, concept demo#A, concept demo#A1, `Accept-Language: es` → `[["A1","Alpha one",[["A","Alpha"]]]]`, unchanged from before.
    - The answer is the same with `displayLanguage=es` and with `"language":"es"` on the supplement.
    - Control `Accept-Language: de` → `[["A1","Alpha eins",[["A","Alpha-DE"]]]]`. Languages reach the closure; supplement designations do not.
    - Sending tx-resource again on step 2 is now 400 ("…can only be supplied when the table is initialised").
    - Read: `tx/workers/closure.js:421-467` rebuilds txp from the stored config and calls `findCodeSystem(…, txp, ['complete'], null, false, true)` at :442. I have not found why the stored supplement isn't applied.
- **A14** `requests/006-param.json`. Before: parent description "Alpha". Now: "Alpha-DE".
- **A15**
  - `curl -s "$BASE/r4/CodeSystem/\$validate-code?url=http%3A%2F%2Funitsofmeasure.org&code=mg%2F%2FdL"` → result=false "Unknown code 'mg//dL' … version '2.2'".
  - `$subsumes …codeA=%2Fmin&codeB=mg%2F%2FdL` → 404. Before (dd79eac): 200 not-subsumed.
  - `mg///dL` and `mg/` → false; `mg/dL` and `/min` → true.
- **A16** (GET `$BASE/VCL?vcl=…`, curls in `out/index.json`)
  - 041a: `{"include":[{"system":"urn:iso:std:iso:4217","concept":[{"code":"USD"}]}]}`. Was 400.
  - 041b: system kept.
  - 041c: plain `{"system":G,"version":"4.0.1"}`.
  - 041d: one include with system and valueSet (an intersection; it expands to 0, which is correct).
  - 041e: include male, female + include valueSet `http://fhir.org/VCL?v1=…`. Expanding that compose gives [male, female, other, unknown], which is correct.
- **B1** Fixed: `requests/016-url.json` → 400 "The parameter 'url' has a valueInteger, but its value must be a string…" (was 500); `016-code` → 400; `count=abc` → 400; `valueInteger:"x"` → 400.
  **Still failing:**
  `curl -s -X POST "$BASE/r4/CodeSystem/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"coding","valueCoding":{"system":"http://hl7.org/fhir/administrative-gender","code":42}}]}'`
  → 200 with `{"name":"code","valueCode":42}` in the answer.
  `curl -s -X POST "$BASE/r4/ValueSet/\$validate-code" -H "Content-Type: application/fhir+json" -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"codeableConcept","valueCodeableConcept":{"coding":[{"system":"http://hl7.org/fhir/administrative-gender","code":42,"display":7}]}}]}'`
  → 200 echoing `"code":42,"display":7`.
  Expected 400 as for top-level `valueCode:42`. Also lenient: activeOnly `valueString:"true"` is accepted ("nope" → 400).
- **B2** `requests/038-emptyver|038-emptyurl|038-nopipe.json`. Before: 200/200/500. Now: all 400 "The value 'http://loinc.org|' of the parameter 'force-system-version' isn't valid: it must be the url of a code system, then '|', then the version".
- **B3** The body parameter `cache-id` (body, part, query) → 400 "The parameter 'cache-id' is no longer supported: start a cache with $cache-control (mode=start), and send the cache-id it returns in the HTTP header 'X-Cache-Id'". With `X-Cache-Id`: a batch with a tx-resource CodeSystem then a later `$validate-code` with the same header and no tx-resource → result true (cached). `X-Cache-Id: never-issued-id` on batch → 404, as on `$validate-code`. The changelog cites the tx-ecosystem withdrawal. Defensible.
- **B4** `requests/002.json` → one unclosed + one reason (was two each).
- **B5**
  - `curl -s "$BASE/r4/CodeSystem/\$validate-code?url=urn:ietf:bcp:13&code=text%2Fplain%3B%20%3Dv"` → result=false + issue "isn't a valid media type (RFC 9110 section 8.3.1): the error is at character 13" (was true).
  - `…code=text%2Fplain%3Bcharset%3D%22utf-8%22%3Bfoo%3D%22a%3Bb%22` → normalized-code `text/plain; charset="utf-8"; foo="a;b"` (was corrupted).
- **B6** `requests/010-reverse.json` → total 2 [251061000, 414545008] (was 0).
- **B7**
  - `<<125605004.363698007` → 1043 (was 400).
  - Chained MINUS → 400 "an exclusion (MINUS) has one expression on each side (ECL 6.4); use round brackets" (was 200 2664).
  - Bracketed form → 2664. `#250` / `#0.5` still parse.
- **B8**
  - `code=73211009%7CDiabetes%20mellitus%7C` → normalized-code 73211009.
  - `===73211009` → 73211009.
  - `<<<73211009` → no normalized-code (the normal form keeps `<<<`, per the changelog). `<<<64572001:{…}` display keeps `<<<`.
- **B9** `requests/031.json` → property ["normalForm"] (was ["normalForm","363698007"]).
- **B10** `requests/044.json` → result=false "Wrong Display Name 'Wrong' for http://example.org/cs/syn#SYN. There is no known display for this code (for the language(s) '--'), only the designation 'Deutsches Synonym' (de)". Before: result=true warning "0 choices". "Deutsches Synonym" as the display → true.
- **B11** `requests/012-wrong.json` → "one of 2 choices: 'Beta' or 'Beta alt'".
- **B12** `requests/003-example.json` → 422 "…Valid versions: 2026-01 (known, but its content is example, so it can't be used)". `not-present` gives the same.
- **B13** `requests/032.json` → "Unknown Code 'NOPE' in the CodeSystem 'http://example.org/cs/demo' - note that…".
- **B14** `requests/033.json` → "Valid display is '1' (en)".
- **B15** `requests/009.json` → the imported gender rows have version 4.0.1.
- **B16** `requests/004-partof|004-groupedby.json` → 422 "…has hierarchyMeaning = part-of, so its hierarchy does not describe subsumption, and subsumption cannot be tested". `$closure` was not run for this.
- **B17** `requests/024.json` → [A1, A].
- **B18** `requests/037.json` → [A1, A2, B].

## New problems
- **N1 (ran + read).** Package concept-map and value-set caches made by an older FHIRsmith survive the upgrade and serve the old R4→R5 conversion.
  - `tx/cm/cm-package.js:33` (`.conceptmaps-2.db`) and `tx/vs/vs-package.js:33` (`.valuesets-2.db`) keep their names, unchanged since ed76351.
  - `initialize()` rebuilds only a missing or incomplete cache.
  - With a 2026-11-16 cache, ConceptMap/102 still lost 7 products after the A3 fix. Deleting the file fixed it.
  - The `xv-valueset.js` changes in this release (+105 lines) are exposed the same way for package value sets. I read this; I did not test it.
  - Fix: bump the cache names, or store a converter version in the cache and check it.
- **N2 (read, not run).** The tx-ecosystem expectation `omop/omop-lookup-code3-response-parameters.json` in our local copies (2026-11-05, 11-19, 11-29) has `valueDate` for valid-start/end-date; upstream now emits `valueDateTime`. I did not establish whether the runner's comparison accepts this. Upstream claims all 6529 tests pass on tests 1.12.0 "current".

## Part 2 (ran, R4, origin/main)
LOINC loaded: **2.83** (`Loinc_2.83f.db`). Statuses in that file (sqlite3 -readonly): 14320-6 DEPRECATED, 20406-5 DEPRECATED, 101155-0 DISCOURAGED, 8867-4 ACTIVE (control).
OMOP: fixture version 20240716 (189 concepts, 14 D, 9 U). Concepts used: 40485492 "Afebrile seizure" (D), 44790758 "Patient admits to alcohol use" (U), 3000483 valid (control).

### (a) LOINC
| | DEPRECATED (14320-6, 20406-5) | DISCOURAGED (101155-0) |
|---|---|---|
| CodeSystem `$validate-code` | result true, `status: deprecated`, warning "…is deprecated and its use should be reviewed", **no `inactive`** | result true, **`inactive: true`**, `status: DISCOURAGED`, warning "…has a status of DISCOURAGED and its use should be reviewed" |
| ValueSet (all LOINC) `$validate-code` | true | true, inactive true |
| same, `compose.inactive=false` | **true** | **false**: "The concept '101155-0' is valid but is not active" + not in value set |
| same, `activeOnly=true` | **true** | **false** |
| `$lookup property=*` | `inactive=false`, `STATUS=DEPRECATED` | `inactive=true`, `STATUS=DISCOURAGED` |
| `$expand` inline (both listed) | kept, no inactive | kept, `inactive: true` |
| `$expand activeOnly=true` | **kept** | dropped |
| `$expand compose.inactive=false` | **kept** | dropped |

Code (read): `tx/cs/cs-loinc.js:309-311` `#statusIsInactive(status) { return status == 'DISCOURAGED'; }`; `:397-400` isInactive; `:407-410` isDeprecated returns false; `:402-405` getStatus feeds the deprecated warning.

### (b) OMOP
For both the D and the U concept:
- `$validate-code` (CodeSystem; ValueSet of all OMOP; with compose.inactive=false; with activeOnly=true): result **true**, no issues, no inactive or status parameter.
- `$lookup`: `inactive=false` plus `invalid-reason` D/U (valueString).
- `$expand` (plain, activeOnly, compose.inactive=false): all three kept, none flagged inactive.

Code (read): `tx/cs/cs-omop.js:209-217`.

### Tests and docs pinning these behaviours (read)
- `tests/tx/sqlite-v2-loinc.test.js:209` "inactive iff DISCOURAGED" (10550-2 DEPRECATED stays active).
- `tests/tx/sqlite-v2-loinc.test.js:538, :548` (activeOnly / count=0 drop only DISCOURAGED).
- `tests/cs/cs-loinc.test.js:540, :616`.
- Importers `tx/importers/import-loinc-v2.module.js:9-10, 221, 239` and `import-loinc-v2-classic.module.js:11, 90` write `active: st !== 'DISCOURAGED'` into sqlite-v2 files, so the rule is baked into the data.
- OMOP: `tests/cs/cs-omop.test.js:202-207` asserts isInactive/isDeprecated false (for sampleConcepts[0] only).
- The tx-ecosystem suite is not vendored. `tests/tx/test-cases.test.js:8734` (loinc-validate-discouraged-code) and `:12983` (omop-lookup-code3) run it; `tx/tests/test-cases-version.js` gives 1.12.0 "current".
- tx-ecosystem (local `task161/suite-20261129/tests`, same in the IG checkouts `txeco` and `upstream-1118b`):
  - `loinc/loinc-validate-code-discouraged-response-parameters.json`: 52495-9 DISCOURAGED → inactive true, INACTIVE_CONCEPT_FOUND.
  - `loinc/loinc-expand-status-response-valueSet.json`: DISCOURAGED codes inactive true, incl. 101155-0. `-total` pins 2224.
  - `loinc/loinc-expand-concept-is-a-response-valueSet.json`: DEPRECATED 14320-6, 17969-7, 41741-0, 42806-0, 629-6 with property status=DEPRECATED and no `inactive`. `loinc-expand-all-limited-response-valueSet.json`: 100653-5, likewise.
  - `omop/omop-lookup-code3-*`: code 3033733 (invalid_reason D) expects `inactive=false` and `invalid-reason=D`.

So the community suite currently pins all three behaviours this report questions.

### Copy-pasteable requests and trimmed answers
`$BASE` here = `http://127.0.0.1:PORT/r4`. Full answers: `out/p2-loinc.json`, `out/p2-omop.json`.

#### p2-loinc

**validate-code CodeSystem 14320-6 (DEPRECATED)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=http%3A%2F%2Floinc.org&code=14320-6' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "14320-6", "version": "2.83", "display": "Deprecated Bacteria identified in Urine by Culture @1:100", "status": "deprecated", "message": "The concept '14320-6' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '14320-6' is deprecated and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system) 14320-6 (DEPRECATED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"14320-6"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "14320-6", "version": "2.83", "display": "Deprecated Bacteria identified in Urine by Culture @1:100", "status": "deprecated", "message": "The concept '14320-6' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '14320-6' is deprecated and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system, compose.inactive=false) 14320-6 (DEPRECATED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"14320-6"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "14320-6", "version": "2.83", "display": "Deprecated Bacteria identified in Urine by Culture @1:100", "status": "deprecated", "message": "The concept '14320-6' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '14320-6' is deprecated and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system) activeOnly=true 14320-6 (DEPRECATED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"14320-6"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "14320-6", "version": "2.83", "display": "Deprecated Bacteria identified in Urine by Culture @1:100", "status": "deprecated", "message": "The concept '14320-6' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '14320-6' is deprecated and its use should be reviewed"]]}
```

**lookup 14320-6 (DEPRECATED)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=14320-6&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "Logical Observation Identifier Names and Codes (LOINC)", "code": "14320-6", "system": "http://loinc.org", "version": "2.83", "display": "Deprecated Bacteria identified in Urine by Culture @1:100", "abstract": false, "designation": [["language", "en-US"], ["use", {"system": "http://loinc.org", "code": "ConsumerName", "display": "ConsumerName"}], ["value", "Bacterial culture, Urine"]]}, "status-props": [[["code", "inactive"], ["value", false]], [["code", "STATUS"], ["value", "DEPRECATED"]]], "issues": []}
```

**validate-code CodeSystem 20406-5 (DEPRECATED)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=http%3A%2F%2Floinc.org&code=20406-5' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "20406-5", "version": "2.83", "display": "Deprecated Glucose [Mass/volume] in Urine by Test strip", "status": "deprecated", "message": "The concept '20406-5' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '20406-5' is deprecated and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system) 20406-5 (DEPRECATED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"20406-5"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "20406-5", "version": "2.83", "display": "Deprecated Glucose [Mass/volume] in Urine by Test strip", "status": "deprecated", "message": "The concept '20406-5' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '20406-5' is deprecated and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system, compose.inactive=false) 20406-5 (DEPRECATED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"20406-5"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "20406-5", "version": "2.83", "display": "Deprecated Glucose [Mass/volume] in Urine by Test strip", "status": "deprecated", "message": "The concept '20406-5' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '20406-5' is deprecated and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system) activeOnly=true 20406-5 (DEPRECATED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"20406-5"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "20406-5", "version": "2.83", "display": "Deprecated Glucose [Mass/volume] in Urine by Test strip", "status": "deprecated", "message": "The concept '20406-5' is deprecated and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '20406-5' is deprecated and its use should be reviewed"]]}
```

**lookup 20406-5 (DEPRECATED)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=20406-5&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "Logical Observation Identifier Names and Codes (LOINC)", "code": "20406-5", "system": "http://loinc.org", "version": "2.83", "display": "Deprecated Glucose [Mass/volume] in Urine by Test strip", "abstract": false, "designation": [["language", "en-US"], ["use", {"system": "http://loinc.org", "code": "ConsumerName", "display": "ConsumerName"}], ["value", "Glucose, Urine"]]}, "status-props": [[["code", "inactive"], ["value", false]], [["code", "STATUS"], ["value", "DEPRECATED"]]], "issues": []}
```

**validate-code CodeSystem 101155-0 (DISCOURAGED)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=http%3A%2F%2Floinc.org&code=101155-0' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "101155-0", "version": "2.83", "display": "Alpha hydroxyetizolam/Creatinine [Mass Ratio] in Urine by Confirmatory method", "inactive": true, "status": "DISCOURAGED", "message": "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system) 101155-0 (DISCOURAGED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"101155-0"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "101155-0", "version": "2.83", "display": "Alpha hydroxyetizolam/Creatinine [Mass Ratio] in Urine by Confirmatory method", "inactive": true, "status": "DISCOURAGED", "message": "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed"}, "status-props": [], "issues": [["warning", "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system, compose.inactive=false) 101155-0 (DISCOURAGED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"101155-0"}]}'
```

```json
{"params": {"version": "2.83", "result": false, "system": "http://loinc.org", "code": "101155-0", "display": "Alpha hydroxyetizolam/Creatinine [Mass Ratio] in Urine by Confirmatory method", "inactive": true, "status": "DISCOURAGED", "message": "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed; The concept '101155-0' is valid but is not active; The provided code 'http://loinc.org#101155-0' is not in the value set 'http://example.org/vs/p2'"}, "status-props": [], "issues": [["error", "The concept '101155-0' is valid but is not active"], ["error", "The provided code 'http://loinc.org#101155-0' is not in the value set 'http://example.org/vs/p2'"], ["warning", "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed"]]}
```

**validate-code ValueSet(all of system) activeOnly=true 101155-0 (DISCOURAGED)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"101155-0"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"version": "2.83", "result": false, "system": "http://loinc.org", "code": "101155-0", "display": "Alpha hydroxyetizolam/Creatinine [Mass Ratio] in Urine by Confirmatory method", "inactive": true, "status": "DISCOURAGED", "message": "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed; The concept '101155-0' is valid but is not active; The provided code 'http://loinc.org#101155-0' is not in the value set 'http://example.org/vs/p2'"}, "status-props": [], "issues": [["error", "The concept '101155-0' is valid but is not active"], ["error", "The provided code 'http://loinc.org#101155-0' is not in the value set 'http://example.org/vs/p2'"], ["warning", "The concept '101155-0' has a status of DISCOURAGED and its use should be reviewed"]]}
```

**lookup 101155-0 (DISCOURAGED)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=101155-0&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "Logical Observation Identifier Names and Codes (LOINC)", "code": "101155-0", "system": "http://loinc.org", "version": "2.83", "display": "Alpha hydroxyetizolam/Creatinine [Mass Ratio] in Urine by Confirmatory method", "abstract": false, "designation": [["language", "en-US"], ["use", {"system": "http://loinc.org", "code": "ConsumerName", "display": "ConsumerName"}], ["value", "Alpha hydroxyetizolam/Creatinine, Urine"]]}, "status-props": [[["code", "inactive"], ["value", true]], [["code", "STATUS"], ["value", "DISCOURAGED"]]], "issues": []}
```

**validate-code CodeSystem 8867-4 (ACTIVE)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=http%3A%2F%2Floinc.org&code=8867-4' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "8867-4", "version": "2.83", "display": "Heart rate"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) 8867-4 (ACTIVE)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"8867-4"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "8867-4", "version": "2.83", "display": "Heart rate"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system, compose.inactive=false) 8867-4 (ACTIVE)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"8867-4"}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "8867-4", "version": "2.83", "display": "Heart rate"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) activeOnly=true 8867-4 (ACTIVE)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org"}]}}},{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"8867-4"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"result": true, "system": "http://loinc.org", "code": "8867-4", "version": "2.83", "display": "Heart rate"}, "status-props": [], "issues": []}
```

**lookup 8867-4 (ACTIVE)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&code=8867-4&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "Logical Observation Identifier Names and Codes (LOINC)", "code": "8867-4", "system": "http://loinc.org", "version": "2.83", "display": "Heart rate", "abstract": false, "designation": [["language", "de-AT"], ["use", {"system": "http://loinc.org", "code": "LinguisticVariantDisplayName", "display": "LinguisticVariantDisplayName"}], ["value", "Puls"]]}, "status-props": [[["code", "inactive"], ["value", false]], [["code", "STATUS"], ["value", "ACTIVE"]]], "issues": []}
```

**expand inline enumerated** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org","concept":[{"code":"14320-6"},{"code":"20406-5"},{"code":"101155-0"},{"code":"8867-4"}]}]}}}]}'
```

```json
{"total": 4, "contains": [{"code": "14320-6", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "20406-5", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "101155-0", "inactive": true, "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DISCOURAGED"}]}]}, {"code": "8867-4"}], "params": [["used-codesystem", "http://loinc.org|2.83"]]}
```

**expand inline enumerated activeOnly=true** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org","concept":[{"code":"14320-6"},{"code":"20406-5"},{"code":"101155-0"},{"code":"8867-4"}]}]}}},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"total": 3, "contains": [{"code": "14320-6", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "20406-5", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "8867-4"}], "params": [["activeOnly", true], ["used-codesystem", "http://loinc.org|2.83"]]}
```

**expand inline enumerated compose.inactive=false** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org","concept":[{"code":"14320-6"},{"code":"20406-5"},{"code":"101155-0"},{"code":"8867-4"}]}],"inactive":false}}}]}'
```

```json
{"total": 3, "contains": [{"code": "14320-6", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "20406-5", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "8867-4"}], "params": [["used-codesystem", "http://loinc.org|2.83"]]}
```

**expand inline enumerated property=status,inactive** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"http://loinc.org","concept":[{"code":"14320-6"},{"code":"20406-5"},{"code":"101155-0"},{"code":"8867-4"}]}]}}},{"name":"property","valueString":"status"},{"name":"property","valueString":"inactive"}]}'
```

```json
{"total": 4, "contains": [{"code": "14320-6", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "20406-5", "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DEPRECATED"}]}]}, {"code": "101155-0", "inactive": true, "extension": [{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property", "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "DISCOURAGED"}]}]}, {"code": "8867-4"}], "params": [["used-codesystem", "http://loinc.org|2.83"]]}
```


#### p2-omop

**validate-code CodeSystem 40485492 (invalid_reason_D)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=https%3A%2F%2Ffhir-terminology.ohdsi.org&code=40485492' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "40485492", "version": "20240716", "display": "Afebrile seizure"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) 40485492 (invalid_reason_D)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"40485492"}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "40485492", "version": "20240716", "display": "Afebrile seizure"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system, compose.inactive=false) 40485492 (invalid_reason_D)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"40485492"}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "40485492", "version": "20240716", "display": "Afebrile seizure"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) activeOnly=true 40485492 (invalid_reason_D)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"40485492"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "40485492", "version": "20240716", "display": "Afebrile seizure"}, "status-props": [], "issues": []}
```

**lookup 40485492 (invalid_reason_D)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=https%3A%2F%2Ffhir-terminology.ohdsi.org&code=40485492&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "OMOP Unified Vocabularies", "code": "40485492", "system": "https://fhir-terminology.ohdsi.org", "version": "20240716", "display": "Afebrile seizure", "abstract": false, "designation": [["language", "en"], ["use", {"system": "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra", "code": "preferredForLanguage", "display": "Preferred For Language"}], ["value", "Afebrile seizure"]]}, "status-props": [[["code", "inactive"], ["value", false]], [["code", "valid-start-date"], ["value", "2010-01-31"]], [["code", "valid-end-date"], ["value", "2023-12-01"]], [["code", "invalid-reason"], ["value", "D"]]], "issues": []}
```

**validate-code CodeSystem 44790758 (invalid_reason_U)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=https%3A%2F%2Ffhir-terminology.ohdsi.org&code=44790758' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "44790758", "version": "20240716", "display": "Patient admits to alcohol use"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) 44790758 (invalid_reason_U)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"44790758"}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "44790758", "version": "20240716", "display": "Patient admits to alcohol use"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system, compose.inactive=false) 44790758 (invalid_reason_U)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"44790758"}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "44790758", "version": "20240716", "display": "Patient admits to alcohol use"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) activeOnly=true 44790758 (invalid_reason_U)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"44790758"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "44790758", "version": "20240716", "display": "Patient admits to alcohol use"}, "status-props": [], "issues": []}
```

**lookup 44790758 (invalid_reason_U)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=https%3A%2F%2Ffhir-terminology.ohdsi.org&code=44790758&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "OMOP Unified Vocabularies", "code": "44790758", "system": "https://fhir-terminology.ohdsi.org", "version": "20240716", "display": "Patient admits to alcohol use", "abstract": false, "designation": [["language", "en"], ["use", {"system": "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra", "code": "preferredForLanguage", "display": "Preferred For Language"}], ["value", "Patient admits to alcohol use"]]}, "status-props": [[["code", "inactive"], ["value", false]], [["code", "valid-start-date"], ["value", "2006-10-02"]], [["code", "valid-end-date"], ["value", "2018-04-01"]], [["code", "invalid-reason"], ["value", "U"]]], "issues": []}
```

**validate-code CodeSystem 3000483 (valid)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$validate-code?url=https%3A%2F%2Ffhir-terminology.ohdsi.org&code=3000483' -H 'Accept: application/fhir+json'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "3000483", "version": "20240716", "display": "Glucose [Mass/volume] in Blood"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) 3000483 (valid)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"3000483"}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "3000483", "version": "20240716", "display": "Glucose [Mass/volume] in Blood"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system, compose.inactive=false) 3000483 (valid)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"inactive":false,"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"3000483"}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "3000483", "version": "20240716", "display": "Glucose [Mass/volume] in Blood"}, "status-props": [], "issues": []}
```

**validate-code ValueSet(all of system) activeOnly=true 3000483 (valid)** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$validate-code' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"system","valueUri":"https://fhir-terminology.ohdsi.org"},{"name":"code","valueCode":"3000483"},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"params": {"result": true, "system": "https://fhir-terminology.ohdsi.org", "code": "3000483", "version": "20240716", "display": "Glucose [Mass/volume] in Blood"}, "status-props": [], "issues": []}
```

**lookup 3000483 (valid)** — HTTP 200

```bash
curl -s '$BASE/CodeSystem/$lookup?system=https%3A%2F%2Ffhir-terminology.ohdsi.org&code=3000483&property=*' -H 'Accept: application/fhir+json'
```

```json
{"params": {"name": "OMOP Unified Vocabularies", "code": "3000483", "system": "https://fhir-terminology.ohdsi.org", "version": "20240716", "display": "Glucose [Mass/volume] in Blood", "abstract": false, "designation": [["language", "en"], ["use", {"system": "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra", "code": "preferredForLanguage", "display": "Preferred For Language"}], ["value", "Glucose [Mass/volume] in Blood"]]}, "status-props": [[["code", "inactive"], ["value", false]], [["code", "valid-start-date"], ["value", "1970-01-01"]], [["code", "valid-end-date"], ["value", "2099-12-31"]]], "issues": []}
```

**expand inline enumerated** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org","concept":[{"code":"40485492"},{"code":"44790758"},{"code":"3000483"}]}]}}}]}'
```

```json
{"total": 3, "contains": [{"code": "40485492"}, {"code": "44790758"}, {"code": "3000483"}], "params": [["used-codesystem", "https://fhir-terminology.ohdsi.org|20240716"]]}
```

**expand inline enumerated activeOnly=true** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org","concept":[{"code":"40485492"},{"code":"44790758"},{"code":"3000483"}]}]}}},{"name":"activeOnly","valueBoolean":true}]}'
```

```json
{"total": 3, "contains": [{"code": "40485492"}, {"code": "44790758"}, {"code": "3000483"}], "params": [["activeOnly", true], ["used-codesystem", "https://fhir-terminology.ohdsi.org|20240716"]]}
```

**expand inline enumerated compose.inactive=false** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org","concept":[{"code":"40485492"},{"code":"44790758"},{"code":"3000483"}]}],"inactive":false}}}]}'
```

```json
{"total": 3, "contains": [{"code": "40485492"}, {"code": "44790758"}, {"code": "3000483"}], "params": [["used-codesystem", "https://fhir-terminology.ohdsi.org|20240716"]]}
```

**expand inline enumerated property=status,inactive** — HTTP 200

```bash
curl -s -X POST '$BASE/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -H 'Accept: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/p2","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org","concept":[{"code":"40485492"},{"code":"44790758"},{"code":"3000483"}]}]}}},{"name":"property","valueString":"status"},{"name":"property","valueString":"inactive"}]}'
```

```json
{"total": 3, "contains": [{"code": "40485492"}, {"code": "44790758"}, {"code": "3000483"}], "params": [["used-codesystem", "https://fhir-terminology.ohdsi.org|20240716"]]}
```

