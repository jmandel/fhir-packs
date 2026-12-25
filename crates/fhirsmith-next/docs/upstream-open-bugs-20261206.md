# Active Upstream Issues in `HealthIntersections/FHIRsmith` (`origin/main` `585781b4`..`456744bf`)

**Target audited:** `HealthIntersections/FHIRsmith` `origin/main` commits `585781b4` (`v1.1.1`) and `456744bf` (`v1.1.2-snapshot`)  
**Cross-checked against:** `sqlite-v2` PR #489 (`sqlite-v2-format-round2` tip `fec10d4a`..`7c27a3f3`)  
**Verification date:** 2026-12-06 — every issue below was **live-reproduced** against `origin/main` using the minimal `curl` commands included in this report.

---

## Executive Summary

Coalescing all active open items (merging shared root causes and splitting bundled multi-bug entries) yields **41 unique, actionable upstream issues** on `origin/main` `456744bf`:

| Impact Group | Total | Affects `main` + PR #489 | Classic Provider Only *(fixed on `sqlite-v2` in PR #489)* |
|---|---:|---:|---:|
| **1. HTTP 500 Server Crashes** | **9** | 7 | 2 (`ISS-06`, `ISS-07`) |
| **2. Invalid JSON, Schema Violations & Corrupt Data** | **8** | 7 | 1 (`ISS-14`) |
| **3. Wrong Semantic Results — Core Engine, VCL, Lookup & i18n** | **6** | 6 | 0 |
| **4. Wrong Semantic Results — SNOMED, CPT & NDC Providers** | **7** | 1 (`ISS-22`) | 6 (`ISS-23`–`ISS-28`) |
| **5. Protocol, Validation, Diagnostics & Output Bugs** | **11** | 10 | 1 (`ISS-36`) |
| **Total Active Unique Issues** | **41** | **31** | **10** |

> **Reproducer conventions:** Set these shell variables before running any `curl` command below:
> ```bash
> export HOST="http://localhost:3000"
> export R4="$HOST/r4"
> export R5="$HOST/r5"
> ```
> Most reproducers are completely self-contained (inline `tx-resource` / `valueSet` payloads or FHIR core `administrative-gender`). Edition-specific issues (`ISS-05`–`ISS-07`, `ISS-08` part b, `ISS-12`, `ISS-14`, `ISS-22`–`ISS-28`, `ISS-36`) note which loaded package or edition they require.

---

## Master Index

| ID | Severity | Area | Summary | `585781b4` Primary Location | PR #489 (`fec10d4a`) | Ledger Ref |
|---|---|---|---|---|---|---|
| [`ISS-01`](#iss-01) | Critical (500) | Search | Repeated query params & non-string `_search` JSON crash `/CodeSystem`, `/ValueSet`, `/ConceptMap` with 500 (and comma-join `Bundle.link.url`) | `tx/workers/search.js:163-200,384` | Open | `046 + 074` |
| [`ISS-02`](#iss-02) | Critical (500) | Batch | `GET /ValueSet/$batch-validate-code` and `GET /CodeSystem/$batch-validate-code` crash with HTTP 500 `TypeError` | `tx/tx.js:1362,1425`, `batch-validate.js:88` | Open | `047` |
| [`ISS-03`](#iss-03) | Critical (500) | Expand / Compare | `ValueSet.compose.lockedDate` returns HTTP 500 `business-rule` instead of 422 | `tx/workers/worker.js:1436-1441` | Open | `048` |
| [`ISS-04`](#iss-04) | Critical (500) | Parameters | Multi-`value[x]` parameter bypasses `parameter-types.js`, crashing `$expand`/`$lookup`/`$translate` (500) or emitting invalid `valueCode: {}` | `tx/library/parameter-types.js:52-59` | Open | `049` |
| [`ISS-05`](#iss-05) | Critical (500) | OMOP | OMOP whole-system `$expand` throws raw `Error` (HTTP 500) instead of 422 | `tx/cs/cs-omop.js:489-497` | Open *(mirrored)* | `050` |
| [`ISS-06`](#iss-06) | Critical (500) | SNOMED ECL | `_eclExprNode` crashes HTTP 500 on `DottedExpressionConstraint` during SCG `$validate-code` | `tx/cs/cs-snomed.js:2914-2952` | **Fixed** (`7cbc8e57`) | `079` |
| [`ISS-07`](#iss-07) | Critical (500) | SNOMED Filters | `cs-snomed.js` throws raw `Error` (HTTP 500) on unknown `concept is-not-a`, bad `moduleId =`, and bad `<attrSctid> =` | `tx/cs/cs-snomed.js:1007,4277,4322` | **Fixed** (`sqlite-v2`) | *(audit)* |
| [`ISS-08`](#iss-08) | High (Invalid JSON) | VCL & SNOMED SCG | Lexers slice non-BMP UTF-16 surrogate pairs (`\ud83d` / `\ud83e`), emitting invalid RFC 8259 JSON | `vcl/vcl-parser.js:249`, `tx/sct/expressions.js:761,886` | Open | `051 + 068` |
| [`ISS-09`](#iss-09) | High (Schema) | Parameters | `parameter-types.js` & `params.js` accept 32-bit signed FHIR `integer` overflows (`2147483648`), emitting schema-invalid JSON | `tx/library/parameter-types.js:70,126`, `params.js:464` | Open | `081` |
| [`ISS-10`](#iss-10) | High (Schema) | Translate (R5) | R5 `$translate` with R4 `target.equivalence` emits valueless `{"name":"relationship"}` alongside `equivalence` | `tx/workers/translate.js:586-596,690` | Open | `075` |
| [`ISS-11`](#iss-11) | High (Schema) | Lookup | `$lookup` emits invalid empty `description: ""` for displayless `parent`/`child` concepts | `tx/cs/cs-cs.js:1165,1178` | Open | `053b` |
| [`ISS-12`](#iss-12) | High (Schema) | Expand | `expand.js:1194` doubles `cs.system() + cs.system()` and emits non-standard `"example"` param on package-loaded `content: "example"` CS | `tx/workers/expand.js:1194`, `worker.js:200` | Open | `057` |
| [`ISS-13`](#iss-13) | High (Corrupt) | Expand | `expand.js:2622` emits impossible `total: 1` while `contains` has 5 items on fragment + whole-system BCP-47 with `count` | `tx/workers/expand.js:1435,2618-2625` | Open | *(audit)* |
| [`ISS-14`](#iss-14) | High (Corrupt) | SNOMED Filters | `concept in <language-refset>` dereferences description offsets as concepts, returning bogus codes `"40"`, `"80"` | `tx/cs/cs-snomed.js:1101-1108` | **Fixed** (`sqlite-v2`) | *(audit)* |
| [`ISS-15`](#iss-15) | Medium (Protocol) | HTTP / JSON | Malformed JSON request bodies fall through to Express HTML `400 <pre>Bad Request</pre>` instead of FHIR `OperationOutcome` | `tx/tx.js:1221-1227` | Open | `070` |
| [`ISS-16`](#iss-16) | High (Semantic) | VCL / Expand / Validate | VCL `and-code-filter` violates `vsd-3` and `$expand`/`$validate-code` evaluate `concept` + `filter` as UNION instead of INTERSECTION | `vcl/vcl-parser.js:711`, `expand.js:1612`, `validate.js:2051` | Open | `045` |
| [`ISS-17`](#iss-17) | High (Semantic) | VCL / Expand | `$expand` ignores R6 `extension-ValueSet.compose.include.filter.op` (`of`) from `vcl-parser.js`, expanding `.property` to empty | `tx/workers/expand.js:1712`, `vcl-parser.js:783` | Open | `069` |
| [`ISS-18`](#iss-18) | High (Semantic) | Filters | `cs-cs.js` omits structural `parent exists` filter over nested `concept.concept` hierarchy | `tx/cs/cs-cs.js:1519-1530` | Open | `053c` |
| [`ISS-19`](#iss-19) | High (Semantic) | Lookup | `$lookup` passes `''` instead of `null` for missing `version`, failing HTTP 422 `Version inconsistent` when `system` has `\|version` | `tx/workers/lookup.js:111,117`, `provider.js:208` | Open | `058` |
| [`ISS-20`](#iss-20) | High (Semantic) | i18n / Lookup | `cs-cs.js` & `cs-api.js` reverse receiver/arg in `matchesForDisplay`, dropping `de`/`fr`/`es` designations for regional `de-DE` | `tx/cs/cs-cs.js:337,502`, `cs-api.js:318,468` | Open | `055` |
| [`ISS-21`](#iss-21) | Medium (Semantic) | Compare | `$compare` calls `subsumesTest` without checking `hierarchyMeaning`, reporting `superset` on `part-of`/`grouped-by` | `tx/workers/compare.js:625`, `cs-cs.js:974` | Open | `004` |
| [`ISS-22`](#iss-22) | Medium (Grammar) | SNOMED ECL | `tx/sct/ecl.js` accepts 4 malformed ECL 2.2 constructs with HTTP 200 (`[5..2]`, repeated `HISTORY`, empty `\|\|`, `\u00A0` NBSP) | `tx/sct/ecl.js:138,152,225,719,1529` | Open | `071+072+078+082` |
| [`ISS-23`](#iss-23) | High (Semantic) | SNOMED SCG | `$validate-code` drops concrete SCG refinements (`#num`/`"str"`) during ECL membership checks (false negative) | `tx/cs/cs-snomed.js:2860-2870` | **Fixed** (`0304a0c1`) | `067` |
| [`ISS-24`](#iss-24) | Medium (Semantic) | SNOMED Filters | Sole `expressions = true\|false` filter collapses `$expand` to `total: 0` | `tx/cs/cs-snomed.js:4283,4347-4396` | **Fixed** (`sqlite-v2`) | `021` |
| [`ISS-25`](#iss-25) | Medium (Semantic) | SNOMED Search | `#addCodeMatches` duplicates concepts up to 18× on `filter=0`, inflating `total` (`20,184` on a `2,286`-concept edition) | `tx/cs/cs-snomed.js:3151-3170` | **Fixed** (`sqlite-v2`) | *(audit)* |
| [`ISS-26`](#iss-26) | High (Semantic) | CPT | Classic `cs-cpt.js` `modified = true` filter returns `result: false` for modified CPT expressions (`99213:25`) in `$validate-code` | `tx/cs/cs-cpt.js:513-520,553-561` | **Fixed** (`sqlite-v2`) | `052` |
| [`ISS-27`](#iss-27) | High (Semantic) | NDC | Multi-filter `[category = IND, code-type = 11-digit]` is order-dependent (`total: 0` vs `total: 2` when reversed) | `tx/cs/cs-ndc.js:534-538,611` | **Fixed** (`sqlite-v2`) | *(audit)* |
| [`ISS-28`](#iss-28) | Medium (Semantic) | NDC | `cs-ndc.js` omits `iterator()`, so whole-system NDC `$expand` returns `total: 0` for `count=5` vs `1,049,697` for `count=0` | `tx/cs/cs-ndc.js:654` | **Fixed** (`sqlite-v2`) | *(audit)* |
| [`ISS-29`](#iss-29) | Medium (Protocol) | Expand | Sessionless `$expand` omits primary `valueSet` from `additionalResources`, turning circular `valueSet`→`tx-resource` import into `422 not-found` | `tx/workers/worker.js:942-945` | Open | `018` |
| [`ISS-30`](#iss-30) | Medium (Metadata) | Expand | `#beforePage` skips `includeCode` when `offset >= total`, silently dropping `used-supplement` from `expansion.parameter` | `tx/workers/expand.js:857-866,1418` | Open | `054` |
| [`ISS-31`](#iss-31) | Medium (Validate) | Validate | `checkCanonicalStatus*` misreads `ValueSet` wrapper (`!source.experimental`) and calls wrong helper on `CodeSystemProvider` (`635, 919, 1004`) | `tx/workers/validate.js:90-93,635,919,1004` | Open | `056 + 076` |
| [`ISS-32`](#iss-32) | Medium (Diagnostics) | Version Check | `worker.js:1297-1313` (`checkVersion`) interpolates literal `'null'` on versionless CS and appends duplicate `VALUESET_VERSION_CHECK` issues | `tx/workers/worker.js:1303,1305` | Open | `080 + audit` |
| [`ISS-33`](#iss-33) | Medium (Diagnostics) | Validate | `validate.js` fails to clear `list` before fallback `listDisplaysFromCodeSystem`, repeating display choices 2×–3× on `abstract=false`/`exclude` | `tx/workers/validate.js:923,1151,1338` | Open | `053a + 064` |
| [`ISS-34`](#iss-34) | Medium (Diagnostics) | i18n | `i18nsupport.js` runs `.replaceAll("''", "'")` *after* `_substituteParameters`, mangling displays starting with `'` | `library/i18n/i18nsupport.js:146,170,282` | Open | `065` |
| [`ISS-35`](#iss-35) | Medium (Protocol) | Subsumes | `$subsumes` omits `Wrong_type_for_resource_expected` on non-`Parameters` JSON POST bodies (`Bundle`) | `tx/workers/subsumes.js:217-229` | Open | `077` |
| [`ISS-36`](#iss-36) | Low/Med (Display) | SNOMED SCG | `_isPreferredSynonym` ignores `K.usRefset`, picking en-GB (`oesophagogastric`) over en-US (`esophagogastric`) in `normalForm` | `tx/sct/expressions.js:2412-2434` | **Fixed** (`sqlite-v2`) | `073` |
| [`ISS-37`](#iss-37) | Low (Output) | Expand | `listDisplaysFromIncludeConcept` adds a duplicate byte-identical `preferredForLanguage` designation | `tx/workers/expand.js:302-313` | Open | `066` |
| [`ISS-38`](#iss-38) | Critical (500) | XML / Batch | `POST /{ValueSet,CodeSystem}/$batch-validate-code` with `Content-Type: application/xml` crashes HTTP 500 (`reading 'parameter'`) | `server.js:237`, `tx/tx.js:1169-1188`, `batch-validate.js:90-94` | Open | `083` |
| [`ISS-39`](#iss-39) | Critical (500) | XML / Search | `POST /{Type}/_search` with `application/fhir+xml` `<Parameters>` ignores params & corrupts `Bundle.link` (`parameter=%5Bobject+Object%5D`); `application/xml` crashes HTTP 500 | `tx/workers/search.js:67,73,383-388`, `server.js:237` | Open | `084` |
| [`ISS-40`](#iss-40) | High (Protocol) | XML / POST | `POST` operations with `Content-Type: application/xml` silently skip XML body parsing (`req.body === undefined`), returning HTTP 400 missing-parameter | `server.js:237`, `tx/tx.js:1169-1188` | Open | `085` |
| [`ISS-41`](#iss-41) | Medium (Protocol) | HTTP Conneg | `Accept` header `q=` quality-factor inversion returns XML when JSON has higher `q=` weight (`application/fhir+json;q=0.9, application/fhir+xml;q=0.5`) | `tx/tx.js:283-325,930-931,973` | Open | `086` |

---

## 1. HTTP 500 Server Crashes

### <a id="iss-01"></a>ISS-01: Repeated query params and non-string `_search` JSON crash `/CodeSystem`, `/ValueSet`, and `/ConceptMap` search with HTTP 500 (and comma-join `Bundle.link.url`)

- **PR #489 (`fec10d4a`)**: Still open (identical files) | **Ledger ref**: `046 + 074`
- **Location (`585781b4`)**: `tx/workers/search.js:163-165, 186-200, 384-388`; `tx/cm/cm-api.js:88`; `tx/vs/vs-api.js:120`
- **Root cause**: Express parses repeated query parameters (`status=active&status=draft`) as `Array<string>`, and `POST /_search` JSON bodies can supply numbers/objects (`{"version": 4}`). `searchParamsFor` forwards non-string values unmodified to `searchCodeSystems` (`value.toLowerCase()` → `TypeError`), `searchValueSets` (`vs-api.js:120` throws `Error`), and `searchConceptMaps` (`cm-api.js:88` throws `Error`), all returning HTTP 500. When `source=` skips providers on `/ValueSet`, `buildSearchBundle` calls `searchParams.set(key, value)` on the `Array`, rewriting FHIR AND (`status=active&status=draft`) into FHIR OR (`status=active%2Cdraft`) in pagination links.
- **Minimal `curl` reproducers**:
  ```bash
  # 1. Repeated query param on /CodeSystem -> HTTP 500 TypeError
  curl -s -w "\nHTTP %{http_code}\n" "$R4/CodeSystem?status=active&status=draft"

  # 2. Repeated query param on /ConceptMap and /ValueSet -> HTTP 500 Error
  curl -s -w "\nHTTP %{http_code}\n" "$R4/ConceptMap?status=active&status=draft"
  curl -s -w "\nHTTP %{http_code}\n" "$R5/ValueSet?status=active&status=draft&_count=1"

  # 3. Non-string JSON in POST /_search -> HTTP 500 Error
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ConceptMap/_search" \
    -H 'Content-Type: application/json' -d '{"_count":3,"version":4}'

  # 4. Bundle.link.url comma-join when provider loop is bypassed via source=
  curl -s -w "\nHTTP %{http_code}\n" "$R5/ValueSet?source=none&status=active&status=draft&_count=1"
  ```
- **Observed (`585781b4`)**:
  - `/CodeSystem` → **HTTP 500**: `"value.toLowerCase is not a function"`
  - `/ConceptMap`, `/ValueSet`, `POST /_search` → **HTTP 500**: `"Search parameter must have string name and value properties"`
  - `/ValueSet?source=none&...` → **HTTP 200**: `link[0].url` contains `status=active%2Cdraft`
- **Expected & suggested fix**: Expand repeated query params into separate `{ name, value: String(v) }` AND-ed search criteria in `searchParamsFor` (rejecting non-primitive JSON `_search` values with HTTP `400`); apply repeated params as logical AND in `searchCodeSystems`; iterate arrays with `searchParams.append(key, v)` in `buildSearchBundle`.

---

### <a id="iss-02"></a>ISS-02: `GET /ValueSet/$batch-validate-code` and `GET /CodeSystem/$batch-validate-code` crash with HTTP 500 `TypeError`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `047`
- **Location (`585781b4`)**: `tx/tx.js:1362-1371, 1425-1434`; `tx/workers/batch-validate.js:88-98`
- **Root cause**: `tx.js` registers `router.get` handlers for both `$batch-validate-code` endpoints, which invoke `processBatch` where `req.body` is `undefined`, throwing on `params.parameter`.
- **Minimal `curl` reproducers**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" "$R4/ValueSet/\$batch-validate-code"
  curl -s -w "\nHTTP %{http_code}\n" "$R4/CodeSystem/\$batch-validate-code"
  ```
- **Observed (`585781b4`)**: Both return **HTTP 500**: `"Cannot read properties of undefined (reading 'parameter')"`.
- **Expected & suggested fix**: Reject `GET` with HTTP `405 Method Not Allowed` (`OperationOutcome`, `Allow: POST`), and validate `params?.resourceType === 'Parameters' && Array.isArray(params.parameter)` with HTTP `400 invalid`.

---

### <a id="iss-03"></a>ISS-03: `ValueSet.compose.lockedDate` returns HTTP 500 instead of HTTP 422 in `$expand` and `$compare`

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/worker.js:1441`) | **Ledger ref**: `048`
- **Location (`585781b4`)**: `tx/workers/worker.js:1436-1441` (`checkNoLockedDate`), called from `expand.js:2563` and `compare.js:191,196`
- **Root cause**: `new Issue("error", "business-rule", null, null, ...)` omits the 7th `statusCode` argument, so `Issue` defaults to HTTP `500`.
- **Minimal `curl` reproducers**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-locked","status":"active","compose":{"lockedDate":"2025-01-01","include":[{"system":"http://hl7.org/fhir/administrative-gender"}]}}}]}'

  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$compare" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"thisValueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-locked","status":"active","compose":{"lockedDate":"2025-01-01","include":[{"system":"http://hl7.org/fhir/administrative-gender"}]}}},{"name":"otherUrl","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"}]}'
  ```
- **Observed (`585781b4`)**: Both return **HTTP 500** (`code: "business-rule"`, `"Cannot process ValueSet http://example.org/vs-locked due to the presence of a lockedDate on the compose"`).
- **Expected & suggested fix**: Pass `422` as the status code to `new Issue(...)` at `worker.js:1438`.

---

### <a id="iss-04"></a>ISS-04: Multi-`value[x]` parameter bypasses `parameter-types.js`, crashing `$expand`/`$lookup`/`$translate` (HTTP 500) or emitting invalid `valueCode: {}`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `049`
- **Location (`585781b4`)**: `tx/library/parameter-types.js:52-59` (`valueOf`); `library/utils/utilities.js:159-174` (`getValuePrimitive`)
- **Root cause**: `valueOf(p)` inspects only the first `value[x]` property in object-key order and ignores additional `value[x]` properties on the same `Parameters.parameter` entry. Downstream, `getValuePrimitive(p)` checks `valueString` first, picking up an unvalidated `valueString: []` or `valueString: {}`.
- **Minimal `curl` reproducers**:
  ```bash
  # 1. $expand -> HTTP 500
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender","valueString":[]}]}'

  # 2. $validate-code -> HTTP 200 echoing schema-invalid {"name":"code","valueCode":{}} and "[object Object]"
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"system","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"code","valueCode":"male","valueString":{}}]}'

  # 3. $lookup -> HTTP 500
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/CodeSystem/\$lookup" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://hl7.org/fhir/administrative-gender","valueString":{}},{"name":"code","valueCode":"male"}]}'

  # 4. $translate -> HTTP 500
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ConceptMap/\$translate" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://hl7.org/fhir/administrative-gender","valueString":{}},{"name":"code","valueCode":"male"},{"name":"targetSystem","valueUri":"http://example.org/tgt"}]}'
  ```
- **Observed (`585781b4`)**: `$expand` → **HTTP 500** (`url.startsWith is not a function`), `$lookup` → **HTTP 500** (`system must be a string, but got Object`), `$translate` → **HTTP 500** (`canonical.lastIndexOf is not a function`), `$validate-code` → **HTTP 200** with `{"name":"code","valueCode":{}}` and `"Unknown code '[object Object]'"`.
- **Expected & suggested fix**: Enforce FHIR's `0..1` choice-type rule in `parameter-types.js`: reject any `parameter` object with more than one `value[x]` key (or combining `value[x]` with `resource`/`part`) with HTTP `400 invalid`.

---

### <a id="iss-05"></a>ISS-05: OMOP whole-system `$expand` throws raw `Error` (HTTP 500) instead of HTTP 422

- **PR #489 (`fec10d4a`)**: Still open (`cs-omop.js` unchanged; `sqlite-v2` currently mirrors HTTP 500 via `compatibility.wholeSystemRefusalMessage` in `tx/sqlite-v2/provider.js:447-456`) | **Ledger ref**: `050`
- **Requires**: Loaded OMOP edition (`https://fhir-terminology.ohdsi.org`)
- **Location (`585781b4`)**: `tx/cs/cs-omop.js:489-497` (`iterator()` / `nextContext()`)
- **Root cause**: `OMOPServices.iterator()` and `nextContext()` throw a raw `new Error('getNextContext not supported by OMOP - too large to iterate')` instead of a typed HTTP `422` `Issue`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/omop-all","status":"active","compose":{"include":[{"system":"https://fhir-terminology.ohdsi.org"}]}}},{"name":"count","valueInteger":5}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 500** (`code: "exception"`, `"getNextContext not supported by OMOP - too large to iterate"`).
- **Expected & suggested fix**: Throw a typed HTTP `422` `Issue` (`too-costly` / `not-supported`, e.g. `CODESYSTEM_NOT_ENUMERABLE` or `VALUESET_TOO_COSTLY`), and remove the 500-compatibility shim in `sqlite-v2` once fixed upstream.

---

### <a id="iss-06"></a>ISS-06: Classic SNOMED `_eclExprNode` crashes HTTP 500 on `DottedExpressionConstraint` during SCG `$validate-code`

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** in `7cbc8e57` (`tx/sqlite-v2/sct-native.js:369-378`); classic `cs-snomed.js` still open | **Ledger ref**: `079`
- **Requires**: Loaded SNOMED CT edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**: `tx/cs/cs-snomed.js:2914-2952` (`_eclExprNode()`, line `2950`)
- **Root cause**: `_eclExprNode()` omits `case ECLNodeType.DOTTED_EXPRESSION_CONSTRAINT:` when evaluating post-coordinated SCG membership against an ECL constraint, falling into `default: throw new Error(...)`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl-dotted","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"(<< 113331007).363698007.272741003"}]}]}}},{"name":"system","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"204933003 : 363698007 = 113331007"}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 500**: `"Unsupported ECL node type for expression membership: DottedExpressionConstraint"`.
- **Expected & suggested fix**: Return HTTP `200` (`result: false`). Add `case ECLNodeType.DOTTED_EXPRESSION_CONSTRAINT:` to `_eclExprNode()` matching `tx/sqlite-v2/sct-native.js:369-378`.

---

### <a id="iss-07"></a>ISS-07: Classic `cs-snomed.js` throws raw `Error` (HTTP 500) on unknown `concept is-not-a`, invalid `moduleId =`, and invalid `<attrSctid> =` filters

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** (returns 400/422 `Issue`); classic `cs-snomed.js` still open | **Ledger ref**: *(completeness audit — residual from `020`)*
- **Requires**: Loaded SNOMED CT edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**: `tx/cs/cs-snomed.js:1007` (`filterIsNotA`), `4277` (`moduleId =`), `4322` (`<attrSctid> =`)
- **Root cause**: Three SNOMED filter error paths still throw plain `new Error(...)` instead of a typed 400/422 `Issue`, producing HTTP `500` `exception`.
- **Minimal `curl` reproducers**:
  ```bash
  # (a) concept is-not-a <unknown SCTID> -> HTTP 500
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-unk-not","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"concept","op":"is-not-a","value":"999999999"}]}]}}},{"name":"count","valueInteger":5}]}'

  # (b) moduleId = notanid -> HTTP 500
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-bad-mod","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"moduleId","op":"=","value":"notanid"}]}]}}}]}'

  # (c) <attribute SCTID> = notanid -> HTTP 500
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-bad-attr","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"363698007","op":"=","value":"notanid"}]}]}}}]}'
  ```
- **Observed (`585781b4`)**: All three return **HTTP 500** (`code: "exception"`, `"The SNOMED CT Concept 999999999 is not known"` / `"Invalid concept ID: notanid"`).
- **Expected & suggested fix**: Throw a typed HTTP `400` or `422` `Issue` (`invalid` / `vs-invalid`), matching `inactive = maybe` (`4247`) and `mapped:<scheme>` (`4296, 4304`).

---

## 2. Invalid JSON, Schema Violations & Corrupt Data

### <a id="iss-08"></a>ISS-08: VCL and SNOMED SCG parsers slice non-BMP UTF-16 surrogate pairs, emitting invalid RFC 8259 JSON (`\ud83d` / `\ud83e`)

- **PR #489 (`fec10d4a`)**: Still open (both files identical) | **Ledger ref**: `051 + 068`
- **Location (`585781b4`)**:
  - VCL: `vcl/vcl-parser.js:249` (`ch = this.input[this.pos]`)
  - SNOMED SCG: `tx/sct/expressions.js:761, 886-891` (`peekDisp()` returns `this.source[this.cursor]`; same pattern in `fixed()` at line `850`)
- **Root cause**: Both lexers index JS strings by a single 16-bit UTF-16 code unit (`str[pos]`) when building error diagnostics. On any astral Unicode character (e.g. `😀` `U+1F600` or `🩺` `U+1FA7A`), the error message embeds a lone high surrogate (`\uD83D` / `\uD83E`), which `JSON.stringify` emits as `\ud83d` / `\ud83e` — invalid RFC 8259 / UTF-8 JSON rejected by `jq`, `serde_json`, and Python UTF-8 re-encoding.
- **Minimal `curl` reproducers**:
  ```bash
  # (a) VCL (both /VCL and implicit VCL $expand) -> lone \ud83d
  curl -s -w "\nHTTP %{http_code}\n" "$HOST/VCL?vcl=%F0%9F%98%80"
  curl -s -w "\nHTTP %{http_code}\n" "$R4/ValueSet/\$expand?url=http%3A%2F%2Ffhir.org%2FVCL%3Fv1%3D%25F0%259F%2598%2580"

  # (b) SNOMED SCG ($lookup, requires SNOMED CT edition) -> lone \ud83e rejected by jq
  curl -s -X POST "$R4/CodeSystem/\$lookup" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"🩺-test-🧬"},{"name":"property","valueCode":"*"}]}' \
    | tee /dev/stderr | jq .
  ```
- **Observed (`585781b4`)**:
  - VCL → **HTTP 400** containing `Unexpected character: \ud83d at position 0`
  - SNOMED SCG → **HTTP 404** containing `next char = "\ud83e"`; `jq .` fails with `parse error: Invalid \uXXXX\uXXXX surrogate pair escape`
- **Expected & suggested fix**: Extract full Unicode code points with `String.fromCodePoint(str.codePointAt(pos))` (and guard malformed lone input surrogates via `.toWellFormed()`), and ensure `substring(0, 200)` does not split a trailing surrogate pair.

---

### <a id="iss-09"></a>ISS-09: `parameter-types.js`, `params.js`, `fhir-xml.js`, and SNOMED concrete lookup accept 32-bit signed FHIR `integer` overflows, emitting schema-invalid JSON/XML

- **PR #489 (`fec10d4a`..`7c27a3f3`)**: Still open | **Ledger ref**: `081`
- **Location (`585781b4`..`456744bf`)**:
  - `tx/library/parameter-types.js:70, 126-127`; `tx/params.js:464-475` (`Utilities.parseIntOrDefault` in `library/utils/utilities.js:23-26`)
  - `library/fhir/fhir-xml.js:508-513` (`primitive()` parses XML numbers with `Number(s)` without `i32` bounds)
  - `tx/cs/cs-snomed.js:3749`, `tx/sqlite-v2/snomed.js:353` (`456744bf`) / `:382` (`7c27a3f3`), `tx/sct/expressions.js:2108`, `tx/library/parameter-check.js:68`
- **Root cause**: `jsonProblem` checks only `Number.isInteger(value)`, `kindAccepts` checks `/^-?[0-9]+$/`, `fhir-xml.js:512` calls `Number(s)`, and SNOMED concrete `$lookup` checks `Number.isInteger(c.value)` — all omitting FHIR's 32-bit signed `integer` bounds (`-2147483648..2147483647`). In JS, `Number.isInteger(1e+21)` and `Number.isInteger(1e+26)` are `true`. Passing `2147483648` (`2^31`) via `valueInteger`/`valueString` succeeds with HTTP 200 (or reaches HTTP 422 `VALUESET_TOO_COSTLY_PAGE` when combined with `count: 2147483647`); passing `<valueInteger value="999999999999999999999"/>` in XML becomes `1e+21` → `parseInt("1e+21", 10) === 1` (HTTP 200 `count: 1`!); and SNOMED SCG `#99999999999999999999999999` `$lookup` emits schema-invalid `{"name":"value","valueInteger":1e+26}`.
- **Minimal `curl` reproducers**:
  ```bash
  # (a) JSON offset=2147483648 -> HTTP 200 (or HTTP 422 VALUESET_TOO_COSTLY_PAGE with count=2147483647)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"offset","valueInteger":2147483648}]}'

  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://hl7.org/fhir/ValueSet/administrative-gender"},{"name":"count","valueInteger":2147483647},{"name":"offset","valueString":"2147483648"}]}'

  # (b) XML <valueInteger value="999999999999999999999"/> -> HTTP 200 with count=1!
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+xml' -H 'Accept: application/fhir+xml' \
    -d '<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="url"/><valueUri value="http://hl7.org/fhir/ValueSet/administrative-gender"/></parameter><parameter><name value="count"/><valueInteger value="999999999999999999999"/></parameter></Parameters>'

  # (c) SNOMED SCG concrete #99999999999999999999999999 $lookup -> schema-invalid valueInteger: 1e+26
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/CodeSystem/\$lookup" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"763158003 : 1142139005 = #99999999999999999999999999"},{"name":"property","valueCode":"*"}]}'
  ```
- **Observed (`585781b4`..`456744bf`)**: (a) HTTP **200** with `expansion.offset: 2147483648` (or **422** `VALUESET_TOO_COSTLY_PAGE` instead of 400); (b) HTTP **200** with `count: 1` (1 concept); (c) HTTP **200** with `valueInteger: 1e+26`.
- **Expected & suggested fix**: Enforce `-2147483648 <= n <= 2147483647` (plus `>= 1` for `positiveInt` and `>= 0` for `unsignedInt`) in `parameter-types.js`, `fhir-xml.js`, `parameter-check.js`, and SNOMED concrete lookup (returning HTTP `400 invalid` for overflowing parameters and emitting `valueDecimal` when concrete numbers exceed `i32`).

---

### <a id="iss-10"></a>ISS-10: R5 `$translate` with R4-shaped `ConceptMap` (`target.equivalence`) emits valueless `{"name": "relationship"}` alongside `equivalence`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `075`
- **Location (`585781b4`)**: `tx/workers/translate.js:586-596, 690-699`
- **Root cause**: `translate.js` unconditionally pushes `{ name: 'relationship', valueCode: map.relationship }` and `{ name: 'equivalence', valueCode: equivalence }`, relying on an R4 response transform that does not run on R5. When an inline R4-shaped `ConceptMap` has `target.equivalence` and no `target.relationship`, `JSON.stringify` strips `valueCode: undefined`, emitting a schema-invalid valueless `{"name": "relationship"}` part (violating `Parameters.parameter` `inv-1`) next to `equivalence`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ConceptMap/\$translate" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cm-r4"},{"name":"system","valueUri":"http://example.org/src"},{"name":"code","valueCode":"S1"},{"name":"tx-resource","resource":{"resourceType":"ConceptMap","url":"http://example.org/cm-r4","version":"1.0","status":"active","group":[{"source":"http://example.org/src","target":"http://example.org/tgt","element":[{"code":"S1","target":[{"code":"T1","equivalence":"wider"}]}]}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with `match.part` containing `{"name":"relationship"},{"name":"equivalence","valueCode":"wider"}`.
- **Expected & suggested fix**: Normalize incoming R4 `equivalence` to R5 `relationship` (or guard `if (map.relationship)`), emitting only `relationship` on R5 and only `equivalence` on R4/R3, never a valueless part.

---

### <a id="iss-11"></a>ISS-11: `$lookup` emits invalid empty string `description: ""` for displayless `parent`/`child` concepts

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `053b`
- **Location (`585781b4`)**: `tx/cs/cs-cs.js:1165, 1178`
- **Root cause**: `extendLookup` unconditionally pushes `{ name: 'description', valueString: await this.display(...) }` even when `this.display(...)` returns `""`, violating FHIR's non-empty string rule (`ele-1`).
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/CodeSystem/\$lookup" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://example.org/cs-nodisp"},{"name":"code","valueCode":"C"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-nodisp","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","concept":[{"code":"P","concept":[{"code":"C","display":"Child Only"}]}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** containing `{"name":"property","part":[{"name":"code","valueCode":"parent"},{"name":"value","valueCode":"P"},{"name":"description","valueString":""}]}`.
- **Expected & suggested fix**: Guard `const desc = await this.display(...); if (desc) { parts.push({ name: 'description', valueString: desc }); }` at `tx/cs/cs-cs.js:1165, 1178`.

---

### <a id="iss-12"></a>ISS-12: `expand.js:1194` doubles `cs.system() + cs.system()` and emits non-standard `"example"` parameter on package-loaded `content: "example"` CodeSystems

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/expand.js:1194`, `worker.js:200-202`) | **Ledger ref**: `057`
- **Requires**: FHIR R4 core package (`appointment-cancellation-reason|4.0.1`)
- **Location (`585781b4`)**: `tx/workers/expand.js:1194-1196`; `tx/workers/worker.js:200-202`
- **Root cause**: `worker.js:200-202` ignores the `kinds = ['complete', 'fragment']` filter for package-loaded CodeSystems, allowing `content: "example"` CodeSystems to hit `expand.js:1194`'s `else` branch, which has a typo `cs.system() + cs.system()` and uses `cs.contentMode()` (`"example"`) as the expansion parameter name.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-ex","status":"active","compose":{"include":[{"system":"http://terminology.hl7.org/CodeSystem/appointment-cancellation-reason","version":"4.0.1"}]}}},{"name":"count","valueInteger":1}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with `{"name":"example","valueUri":"http://terminology.hl7.org/CodeSystem/appointment-cancellation-reasonhttp://terminology.hl7.org/CodeSystem/appointment-cancellation-reason|4.0.1"}`.
- **Expected & suggested fix**: Fix `cs.system() + cs.system()` → `cs.system()` and either enforce `kinds` on package-loaded CodeSystems in `worker.js:201` (consistent with `tx-resource`) or emit standard `used-codesystem`.

---

### <a id="iss-13"></a>ISS-13: `expand.js:2622` emits impossible `expansion.total` (`total: 1` while `contains` has 5 items) on fragment + whole-system BCP-47 with `count`

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/expand.js:2618-2625`) | **Ledger ref**: *(completeness audit — `b4-fragment-and-grammar`)*
- **Location (`585781b4`)**: `tx/workers/expand.js:1435-1445, 2618-2625`
- **Root cause**: Combining an inline `fragment` CodeSystem (1 concept) with whole-system `urn:ietf:bcp:47` (special-enumeration import) leaves `this.totalStatus === 'set'` with `this.total === 1` after the fragment clause, and `expand.js:2622` still writes `exp.total = this.total` even when `notClosed.value` is true and the imported special enumeration added more codes.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/frag-bcp47","status":"active","compose":{"include":[{"system":"http://example.org/cs/frag"},{"system":"urn:ietf:bcp:47"}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/frag","version":"1.0","status":"active","content":"fragment","concept":[{"code":"F1","display":"Frag 1"}]}},{"name":"count","valueInteger":5}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200**, `valueset-unclosed: true`, **`"total": 1`**, while `contains` has **5 entries** (`F1`, `aa`, `ab`, `ace`, `ach`).
- **Expected & suggested fix**: Call `this.noTotal()` when an unclosed/special-enumeration import renders the total unknown, and never emit `expansion.total < contains.length`.

---

### <a id="iss-14"></a>ISS-14: Classic `cs-snomed.js` `concept in <language-refset>` dereferences description offsets as concept indices, emitting corrupt codes (`"40"`, `"80"`)

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** (returns HTTP 400 `invalid`); classic `cs-snomed.js` still open | **Ledger ref**: *(completeness audit)*
- **Requires**: Loaded SNOMED CT edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**: `tx/cs/cs-snomed.js:1101-1108` (`filterIn()`), contrasting with `_evalMemberOf()` at `1675-1677`
- **Root cause**: Unlike ECL `^`, `filterIn()` passes `this.refSetMembers.getMemberRefs(refSetIndex)` directly into `members` without checking whether the refset holds descriptions rather than concepts, treating raw description byte offsets as concept indices.
- **Minimal `curl` reproducer**:
  ```bash
  # Repro: concept in US English language refset (900000000000509007) -> bogus codes
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-in-lang","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"concept","op":"in","value":"900000000000509007"}]}]}}},{"name":"count","valueInteger":3}]}'

  # Control: ECL ^ 900000000000509007 on the same server properly returns HTTP 400
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-ecl-lang","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"^ 900000000000509007"}]}]}}},{"name":"count","valueInteger":3}]}'
  ```
- **Observed (`585781b4`)**: `concept in 900000000000509007` returns **HTTP 200** with corrupt codes `"100005"`, `"40"`, `"80"` (while ECL `^` returns HTTP `400`).
- **Expected & suggested fix**: Enforce the same concept-refset kind check in `filterIn()` as in `_evalMemberOf()` (`cs-snomed.js:1675-1677`) and return HTTP `400 invalid`.

---

### <a id="iss-15"></a>ISS-15: Malformed JSON request bodies fall through to Express HTML `400 <pre>Bad Request</pre>` instead of a FHIR JSON `OperationOutcome`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `070`
- **Location (`585781b4`)**: `tx/tx.js:1221-1227`
- **Root cause**: The Express error middleware checks only `err.type === 'entity.too.large'`, letting `entity.parse.failed` fall through to Express's default HTML error handler even when `Accept: application/fhir+json` is set.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -i -X POST "$R5/CodeSystem/\$lookup" \
    -H 'Content-Type: application/json' \
    -H 'Accept: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":['
  ```
- **Observed (`585781b4`)**: **HTTP 400**, `Content-Type: text/html; charset=utf-8`, body `<!DOCTYPE html>...<pre>Bad Request</pre>...`.
- **Expected & suggested fix**: Intercept `err.type === 'entity.parse.failed'` alongside `entity.too.large` in `tx/tx.js:1221-1227` and return HTTP `400` `application/fhir+json` `OperationOutcome` (`code: "invalid"`).

---

## 3. Wrong Semantic Results — Core Engine, VCL, Lookup & i18n

### <a id="iss-16"></a>ISS-16: VCL `and-code-filter` violates `vsd-3` and `$expand`/`$validate-code` evaluate `concept` + `filter` as UNION instead of INTERSECTION

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `045`
- **Location (`585781b4`)**: `vcl/vcl-parser.js:711-721, 744-765`; `tx/workers/expand.js:1612, 1683`; `tx/workers/validate.js:2051-2060`
- **Root cause**: VCL `,` is set intersection, but `vcl-parser.js` `merge()` places both `concept` (`male`) and `filter` (`concept is-a female`) into a single `compose.include`, violating FHIR `vsd-3` (`concept.empty() or filter.empty()`). Downstream, `expand.js` and `validate.js` evaluate `concept` and `filter` as a **union**, returning both `male` and `female` instead of the empty intersection.
- **Minimal `curl` reproducers**:
  ```bash
  # 1. /VCL emits vsd-3-violating single include with both concept and filter
  curl -s -w "\nHTTP %{http_code}\n" "$HOST/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%2Cconcept%3C%3Cfemale%29"

  # 2. $expand returns total: 2 (male + female) instead of 0
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://fhir.org/VCL?v1=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%2Cconcept%3C%3Cfemale%29"}]}'

  # 3. $validate-code returns result: true for female instead of false
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://fhir.org/VCL?v1=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%2Cconcept%3C%3Cfemale%29"},{"name":"system","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"code","valueCode":"female"}]}'
  ```
- **Observed (`585781b4`)**: `/VCL` emits both `concept` and `filter` in `include[0]`; `$expand` returns `total: 2` (`male`, `female`); `$validate-code` on `female` returns `result: true`.
- **Expected & suggested fix**: Have `vcl-parser.js` `merge()` return `false` when merging would combine `concept` and `filter` in one `compose.include` (falling back to an implicit `valueSet` reference so `vsd-3` and intersection semantics hold), and/or intersect `concept` with `filter` in `expand.js` and `validate.js`.

---

### <a id="iss-17"></a>ISS-17: `$expand` ignores R6 `extension-ValueSet.compose.include.filter.op` (`of`) emitted by `vcl-parser.js`, expanding `.property` to empty

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/expand.js:1719`) | **Ledger ref**: `069`
- **Location (`585781b4`)**: `vcl/vcl-parser.js:105, 783-796`; `tx/workers/expand.js:1712`
- **Root cause**: `vcl-parser.js` encodes VCL property projection (`{alpha1,alpha1}.parent`) using `op: "="` plus the R6 pre-adoption extension on `_op` (`valueCode: "of"`). `expand.js:1712` passes only `fc.op` (`"="`), evaluating `parent = "alpha1,alpha1"` and silently returning `total: 0`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://fhir.org/VCL?v1=%28http%3A%2F%2Fexample.org%2Fcs-of%29%28%7Balpha1%2Calpha1%7D.parent%29"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-of","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","property":[{"code":"parent","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"}],"concept":[{"code":"alpha","display":"Alpha","concept":[{"code":"alpha1","display":"Alpha 1"}]}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200**, `expansion.total: 0` (omits `alpha`).
- **Expected & suggested fix**: Read the R6 `extension-ValueSet.compose.include.filter.op` extension from `fc._op` in `expand.js` (and `validate.js`) and evaluate `of` (or return `422 FILTER_NOT_UNDERSTOOD` rather than silently running `op: "="`).

---

### <a id="iss-18"></a>ISS-18: `cs-cs.js` omits structural `parent exists` filter over nested `concept.concept` hierarchy

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `053c`
- **Location (`585781b4`)**: `tx/cs/cs-cs.js:1519-1530`
- **Root cause**: `cs-cs.js` implements `_handleChildExistsFilter` for `child exists`, but has no structural handler for `parent exists`. With a declared `parent` property it inspects only explicit `concept.property` entries (missing nested children → `total: 0`); without a declared `parent` property it rejects the filter with `422 FILTER_NOT_UNDERSTOOD`.
- **Minimal `curl` reproducers**:
  ```bash
  # 1. With standard parent property declared -> wrongly returns total: 0 (misses C1)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-pexists","status":"active","compose":{"include":[{"system":"http://example.org/cs-hier","filter":[{"property":"parent","op":"exists","value":"true"}]}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-hier","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","property":[{"code":"parent","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"}],"concept":[{"code":"R","display":"Root","concept":[{"code":"C1","display":"Child 1"}]}]}}]}'

  # 2. Without explicit parent property declaration -> HTTP 422 FILTER_NOT_UNDERSTOOD
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-pexists2","status":"active","compose":{"include":[{"system":"http://example.org/cs-hier2","filter":[{"property":"parent","op":"exists","value":"true"}]}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-hier2","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"is-a","concept":[{"code":"R","display":"Root","concept":[{"code":"C1","display":"Child 1"}]}]}}]}'
  ```
- **Observed (`585781b4`)**: Case 1 → **HTTP 200** `total: 0`; Case 2 → **HTTP 422** `FILTER_NOT_UNDERSTOOD`.
- **Expected & suggested fix**: Add `_handleParentExistsFilter` alongside `_handleChildExistsFilter` in `cs-cs.js`, checking both structural `concept.concept` parents and explicit `parent` properties (`total: 1`, `C1`).

---

### <a id="iss-19"></a>ISS-19: `$lookup` passes `''` instead of `null` for missing `version`, failing HTTP 422 `Version inconsistent` when `system` contains `|version`

- **PR #489 (`fec10d4a`)**: Still open (`lookup.js:111, 117`, plus a new `coding.version || ''` at `lookup.js:459`) | **Ledger ref**: `058`
- **Location (`585781b4`)**: `tx/workers/lookup.js:111, 117`; `tx/provider.js:205-212`
- **Root cause**: `lookup.js` defaults an absent `version` parameter to `''`. In `provider.js:208`, `'' == null` is `false`, so any `$lookup` passing `system|version` without a separate `version` parameter fails with `Version inconsistent: <v> vs `.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" "$R4/CodeSystem/\$lookup?system=http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%7C4.0.1&code=male"
  ```
- **Observed (`585781b4`)**: **HTTP 422**: `"Version inconsistent in http://hl7.org/fhir/administrative-gender|4.0.1: 4.0.1 vs "`.
- **Expected & suggested fix**: Pass `null` instead of `''` in `lookup.js:111, 117` (and guard `if (!version || v === version)` in `tx/provider.js:208`) so `$lookup` returns HTTP `200`.

---

### <a id="iss-20"></a>ISS-20: `cs-cs.js` and `cs-api.js` reverse receiver/argument in `matchesForDisplay`, dropping base-language designations for regional `displayLanguage`

- **PR #489 (`fec10d4a`)**: Still open (note `tx/cs/cs-loinc.js:334` and `tx/sqlite-v2/provider.js:172` share the same reversed call pattern) | **Ledger ref**: `055`
- **Location (`585781b4`)**: `tx/cs/cs-cs.js:337, 350, 502, 513`; `tx/cs/cs-api.js:318, 468`
- **Root cause**: In `library/i18n/languages.js:388-431`, `a.matchesForDisplay(b)` returns `true` when `a` is at least as specific as `b` (`de-DE.matchesForDisplay(de)` is `true`, `de.matchesForDisplay(de-DE)` is `false`). Reversing receiver and argument causes `display()` (used for `$lookup` `parent`/`child` `description` and supplement display lookup) to miss `de` designations when `displayLanguage=de-DE`, contradicting top-level `$lookup` `display`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/CodeSystem/\$lookup" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://example.org/cs-lang"},{"name":"code","valueCode":"C"},{"name":"displayLanguage","valueCode":"de-DE"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-lang","version":"1.0","status":"active","content":"complete","language":"en","hierarchyMeaning":"is-a","concept":[{"code":"P","display":"Parent EN","designation":[{"language":"de","value":"Elternteil DE"}],"concept":[{"code":"C","display":"Child EN","designation":[{"language":"de","value":"Kind DE"}]}]}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200**: top-level `display` is `"Kind DE"`, but `parent.description` falls back to `"Parent EN"` instead of `"Elternteil DE"`.
- **Expected & suggested fix**: Swap receiver and argument to `requestedLang.matchesForDisplay(designationLang)` (and `requestedLang.matchesForDisplay(defaultLanguage/resourceLang)`) across `cs-cs.js`, `cs-api.js`, `cs-loinc.js:334`, and `sqlite-v2/provider.js:172`.

---

### <a id="iss-21"></a>ISS-21: `$compare` calls `subsumesTest` without checking `CodeSystem.hierarchyMeaning`, reporting `superset` on `part-of`/`grouped-by`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `004` *(remaining `$compare` tail; `$subsumes` and `$closure` were fixed in `66b25c2e`)*
- **Location (`585781b4`)**: `tx/workers/compare.js:625`; `tx/cs/cs-cs.js:974-1015`
- **Root cause**: `$subsumes` refuses `part-of`/`grouped-by` (`422 SUBSUMPTION_CS_HIERARCHY_MEANING`) and `$closure` ignores non-`is-a` hierarchies, but `FhirCodeSystemProvider.subsumesTest` still ignores `this.hierarchyMeaning()`. `$compare` invokes `cs.subsumesTest` directly when comparing `is-a` filters. *(Nuance: because `$expand` on `concept is-a` currently still walks nested children on `part-of`, `$compare` returning `superset` agrees with expansion set inclusion even though `subsumesTest()` itself ignores `hierarchyMeaning`.)*
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$compare" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"thisValueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-a","status":"active","compose":{"include":[{"system":"http://example.org/cs-partof","filter":[{"property":"concept","op":"is-a","value":"A"}]}]}}},{"name":"otherValueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-b","status":"active","compose":{"include":[{"system":"http://example.org/cs-partof","filter":[{"property":"concept","op":"is-a","value":"B"}]}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-partof","version":"1.0","status":"active","content":"complete","hierarchyMeaning":"part-of","concept":[{"code":"A","display":"Whole","concept":[{"code":"B","display":"Part"}]}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with `result: "superset"` (for both `part-of` and `grouped-by`, while `$subsumes` on the same CodeSystem returns `422 SUBSUMPTION_CS_HIERARCHY_MEANING`).
- **Expected & suggested fix**: Guard `cs.hierarchyMeaning()` consistently across `subsumesTest` / `compare.js:625` (or document/align `is-a` filter semantics on `part-of`/`grouped-by` CodeSystems).

---

## 4. Wrong Semantic Results — SNOMED, CPT & NDC Providers

### <a id="iss-22"></a>ISS-22: SNOMED CT ECL 2.2 lexer/parser (`tx/sct/ecl.js`) accepts 4 malformed constructs with HTTP 200 instead of HTTP 400

- **PR #489 (`fec10d4a`)**: Still open (`tx/sct/ecl.js` shared unchanged) | **Ledger ref**: `071 + 072 + 078 + 082`
- **Requires**: Loaded SNOMED CT edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**:
  1. `tx/sct/ecl.js:1529-1571, 1663-1672` (`parseCardinality`/`validateAST`): never checks `max === '*' || max >= min` (accepts `[5..2]`).
  2. `tx/sct/ecl.js:719-733` (`parseSubExpressionConstraint`): `while (LFILTER)` loop never enforces `0..1` cardinality on `{{ + HISTORY-* }}` (accepts repeated history blocks).
  3. `tx/sct/ecl.js:152-171` (`ECLLexer.readTerm`): returns `value.trim()` without rejecting empty/whitespace-only pipe terms `||` / `|   |`.
  4. `tx/sct/ecl.js:138, 225` (`skipWhitespace` / `getNextToken`): uses JS `/\s/`, accepting non-ASCII Unicode whitespace (`\u00A0` NBSP) outside strings/terms instead of ECL 2.2 ASCII `ws` (`[ \t\r\n]`).
- **Minimal `curl` reproducers**:
  ```bash
  # 1. Inverted cardinality [5..2] -> HTTP 200 (expected 400 INVALID_ECL)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl-card","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<< 38341003 : [5..2] 363698007 = << 123037004"}]}]}}}]}'

  # 2. Repeated {{ + HISTORY-* }} -> HTTP 200 (expected 400 INVALID_ECL)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl-hist","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<< 763158003 {{ + HISTORY-MIN }} {{ + HISTORY-MAX }}"}]}]}}},{"name":"count","valueInteger":3}]}'

  # 3. Empty pipe term || -> HTTP 200 (expected 400 INVALID_ECL)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl-term","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<< 123037004 ||"}]}]}}},{"name":"count","valueInteger":2}]}'

  # 4. Non-ASCII whitespace \u00A0 (NBSP) -> HTTP 200 (expected 400 INVALID_ECL)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ecl-nbsp","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<<\u00a073211009"}]}]}}},{"name":"count","valueInteger":2}]}'
  ```
- **Observed (`585781b4`)**: All four return **HTTP 200** (`total: 0`, 3 concepts, 2 concepts, and `total: 120`, respectively).
- **Expected & suggested fix**: Return HTTP `400` `OperationOutcome` (`code: "invalid"`, `INVALID_ECL`) for all four (~15 lines total in `tx/sct/ecl.js`: check `max !== '*' && max < min`, track `hasHistory`, reject `!value.trim()` in `readTerm()`, and replace `/\s/` with `/[ \t\r\n]/`).

---

### <a id="iss-23"></a>ISS-23: Classic SNOMED `$validate-code` drops concrete SCG refinements (`#num` / `"str"`) when checking ECL membership

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** in `0304a0c1` (`tx/sqlite-v2/sct-native.js:319-329`); classic `cs-snomed.js` still open | **Ledger ref**: `067`
- **Requires**: Loaded SNOMED CT edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**: `tx/cs/cs-snomed.js:2860-2870` (`_refinementToRel()`)
- **Root cause**: `_refinementToRel()` returns `null` whenever `target === NO_REFERENCE` (line `2868`). Concrete-domain refinements (`#500`, `"str"`) have `NO_REFERENCE`, so they are dropped before `_eclCountMatches()` (which already supports `rel.concrete`) can match them.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-concrete","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"constraint","op":"=","value":"<< 373873005 : 1142139005 >= #100"}]}]}}},{"name":"system","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"763158003 : 1142139005 = #500"}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with `result: false` (`"is not in the value set"`).
- **Expected & suggested fix**: Return `result: true`. Preserve `{ concrete: { kind, value } }` in `_refinementToRel()` (mirroring `tx/sqlite-v2/sct-native.js:319-329`).

---

### <a id="iss-24"></a>ISS-24: Classic SNOMED sole `expressions = true|false` filter collapses `$expand` to `total: 0`

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** (`tx/sqlite-v2/snomed.js:622`); classic `cs-snomed.js` still open | **Ledger ref**: `021`
- **Requires**: Loaded SNOMED CT edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**: `tx/cs/cs-snomed.js:4283-4288, 4347-4396`
- **Root cause**: `filter()` sets only `filter.expressions = (value == 'true')` on a bare `SnomedFilterContext`, leaving `descendants`/`matches`/`members`/`eclWildcard` unset, so `filterSize()` returns `0` and `filterConcept()` returns `null`.
- **Minimal `curl` reproducers**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-expr-false","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"expressions","op":"=","value":"false"}]}]}}},{"name":"count","valueInteger":5}]}'

  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-expr-true","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","filter":[{"property":"expressions","op":"=","value":"true"}]}]}}},{"name":"count","valueInteger":5}]}'
  ```
- **Observed (`585781b4`)**: Both return **HTTP 200** with `total: 0` and no `contains`.
- **Expected & suggested fix**: Select all precoordinated SNOMED concepts (setting `valueset-unclosed: true` only for `expressions = true`), e.g. by setting `filter.eclWildcard = true` in `filter()`.

---

### <a id="iss-25"></a>ISS-25: Classic SNOMED `#addCodeMatches` duplicates concepts up to 18× on `filter=0`, inflating `total`

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`**; classic `cs-snomed.js` still open | **Ledger ref**: *(completeness audit)*
- **Requires**: Loaded SNOMED CT edition
- **Location (`585781b4`)**: `tx/cs/cs-snomed.js:3151-3170` (`#addCodeMatches()`)
- **Root cause**: For `query.code === "0"`, `prefix = 0n`, so every loop iteration `length = 1..18` scans `[0n, 10^(length-1))` without deduplicating `found`, pushing every concept once per `length` above its digit count.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/sct-f0","status":"active","compose":{"include":[{"system":"http://snomed.info/sct","version":"http://snomed.info/xsct/31000003106/version/20250909"}]}}},{"name":"filter","valueString":"0"},{"name":"count","valueInteger":0}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with **`total: 20184`** on a `2,286`-concept SNOMED edition (nearly 9× the entire CodeSystem).
- **Expected & suggested fix**: Return early on `prefix === 0n` (valid SCTIDs never start with `0`) or deduplicate `found` by concept index.

---

### <a id="iss-26"></a>ISS-26: Classic `cs-cpt.js` `modified = true` filter returns `result: false` for modified CPT expressions in `$validate-code`

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** (`tx/sqlite-v2/cpt.js:139-155, 178-179`); classic `cs-cpt.js` still open | **Ledger ref**: `052`
- **Requires**: Loaded CPT edition (`http://www.ama-assn.org/go/cpt`)
- **Location (`585781b4`)**: `tx/cs/cs-cpt.js:513-520, 553-561` (`filterLocate()`)
- **Root cause**: For `modified = true`, `filter()` sets `list = []` and `closed = false`. `filterCheck()` accepts `CPTExpression` when `!set.closed`, but `filterLocate()` only searches `set.list.find(c => c.code === code)` and returns `null`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/cpt-mod","status":"active","compose":{"include":[{"system":"http://www.ama-assn.org/go/cpt","filter":[{"property":"modified","op":"=","value":"true"}]}]}}},{"name":"system","valueUri":"http://www.ama-assn.org/go/cpt"},{"name":"code","valueCode":"99213:25"}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with `result: false` (`"is not in the value set"`).
- **Expected & suggested fix**: Return `result: true`. In `filterLocate()`, locate modified codes via `this.locate(code)` and check `filterCheck()`.

---

### <a id="iss-27"></a>ISS-27: Classic `cs-ndc.js` multi-filter `[category = IND, code-type = 11-digit]` is order-dependent (`total: 0` vs `total: 2`)

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`**; classic `cs-ndc.js` still open | **Ledger ref**: *(completeness audit)*
- **Requires**: Loaded NDC edition (`http://hl7.org/fhir/sid/ndc`)
- **Location (`585781b4`)**: `tx/cs/cs-ndc.js:534-538, 611`
- **Root cause**: `#fillFilterPage()` emits 11-digit `row.Code11` only when the driving first filter sets `spec.code11 = true`. Listing `category = IND` first yields 10-digit hyphenated `row.Code`, which `code-type = 11-digit`'s `filterCheck()` then rejects because `c.code.includes('-')` is `true`.
- **Minimal `curl` reproducers**:
  ```bash
  # Order 1: [category = IND, code-type = 11-digit] -> total: 0 (WRONG)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ndc-2f","status":"active","compose":{"include":[{"system":"http://hl7.org/fhir/sid/ndc","filter":[{"property":"category","op":"=","value":"IND"},{"property":"code-type","op":"=","value":"11-digit"}]}]}}},{"name":"count","valueInteger":5}]}'

  # Order 2 (same AND, reversed): [code-type = 11-digit, category = IND] -> total: 2
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ndc-2f-rev","status":"active","compose":{"include":[{"system":"http://hl7.org/fhir/sid/ndc","filter":[{"property":"code-type","op":"=","value":"11-digit"},{"property":"category","op":"=","value":"IND"}]}]}}},{"name":"count","valueInteger":5}]}'
  ```
- **Observed (`585781b4`)**: Order 1 → **HTTP 200** `total: 0`; Order 2 → **HTTP 200** `total: 2` (`70304000101`, `70304000201`).
- **Expected & suggested fix**: Return `total: 2` regardless of filter order by combining `filterContext.filters` specs in `executeFilters()` before iterating (or emitting both 10- and 11-digit codes from non-`code-type` filters).

---

### <a id="iss-28"></a>ISS-28: Classic `cs-ndc.js` omits `iterator()`, so whole-system NDC `$expand` returns `total: 0` for `count=5` vs `1,049,697` for `count=0`

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`**; classic `cs-ndc.js` still open | **Ledger ref**: *(completeness audit)*
- **Requires**: Loaded NDC edition (`http://hl7.org/fhir/sid/ndc`)
- **Location (`585781b4`)**: `tx/cs/cs-ndc.js:654`
- **Root cause**: `cs-ndc.js` inherits `CodeSystemProvider.iterator()` returning `null`, so `count > 0` silently expands to `total: 0` with no `contains`, while `count=0` calls `totalCount()` and reports `1,049,697`.
- **Minimal `curl` reproducers**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ndc-all","status":"active","compose":{"include":[{"system":"http://hl7.org/fhir/sid/ndc"}]}}},{"name":"count","valueInteger":5}]}'

  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ndc-all","status":"active","compose":{"include":[{"system":"http://hl7.org/fhir/sid/ndc"}]}}},{"name":"count","valueInteger":0}]}'
  ```
- **Observed (`585781b4`)**: `count=5` → **HTTP 200** `total: 0` (empty); `count=0` → **HTTP 200** `total: 1049697`.
- **Expected & suggested fix**: Implement paged iteration in `cs-ndc.js` (or refuse whole-system expansion consistently with `422 CODESYSTEM_NOT_ENUMERABLE`), never silently returning `total: 0`.

---

## 5. Protocol, Validation, Diagnostics & Output Bugs

### <a id="iss-29"></a>ISS-29: Sessionless `$expand` omits primary `valueSet` from `additionalResources`, turning circular `valueSet`→`tx-resource` import into `422 not-found`

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/worker.js:945`) | **Ledger ref**: `018`
- **Location (`585781b4`)**: `tx/workers/worker.js:942-945`; `tx/workers/expand.js:1027`
- **Root cause**: When a request has no `cache-id`, `setupAdditionalResources` sets `this.additionalResources = txResources` and drops `primaryResources` (unlike the cached branches at lines `930, 939`). A `tx-resource` ValueSet `B` importing the primary inline `valueSet` `A` therefore fails with `422 VS_EXP_IMPORT_UNK` instead of `VALUESET_CIRCULAR_REFERENCE`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-cycle-a","status":"active","compose":{"include":[{"valueSet":["http://example.org/vs-cycle-b"]}]}}},{"name":"tx-resource","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-cycle-b","status":"active","compose":{"include":[{"valueSet":["http://example.org/vs-cycle-a"]}]}}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 422** `not-found` (`VS_EXP_IMPORT_UNK`, `"Unable to find included value set 'http://example.org/vs-cycle-a'"`).
- **Expected & suggested fix**: Set `this.additionalResources = txResources.concat(primaryResources);` at `worker.js:944` so cycle detection triggers `400 processing` (`VALUESET_CIRCULAR_REFERENCE`).

---

### <a id="iss-30"></a>ISS-30: `$expand` `#beforePage` skips `includeCode` when `offset >= total`, silently dropping `used-supplement` from `expansion.parameter`

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/expand.js:857-866, 1425`) | **Ledger ref**: `054`
- **Location (`585781b4`)**: `tx/workers/expand.js:431-435, 857-866, 1418`
- **Root cause**: `used-codesystem` is emitted before iteration (`1418`), whereas `cs.listSupplements(false)` is only recorded inside `includeCode`. When `offset >= total` with `count > 0`, `#beforePage` skips every concept, so `used-supplement` disappears from `expansion.parameter`.
- **Minimal `curl` reproducer**:
  ```bash
  # Compare offset=0 (emits used-supplement) vs offset=10 (drops used-supplement):
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-supp","status":"active","extension":[{"url":"http://hl7.org/fhir/StructureDefinition/valueset-supplement","valueCanonical":"http://example.org/cs-supp|1.0"}],"compose":{"include":[{"system":"http://example.org/cs-supp-base","concept":[{"code":"A"},{"code":"B"}]}]}}},{"name":"offset","valueInteger":10},{"name":"count","valueInteger":5},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-supp-base","version":"1.0","status":"active","content":"complete","concept":[{"code":"A","display":"Alpha"},{"code":"B","display":"Beta"}]}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-supp","version":"1.0","status":"active","content":"supplement","supplements":"http://example.org/cs-supp-base|1.0","concept":[{"code":"A","designation":[{"language":"de","value":"Alpha DE"}]},{"code":"B","designation":[{"language":"de","value":"Beta DE"}]}]}}]}'
  ```
- **Observed (`585781b4`)**: With `offset: 10`, `expansion.parameter` includes `used-codesystem` but omits `{"name":"used-supplement","valueUri":"http://example.org/cs-supp|1.0"}` (present at `offset: 0`).
- **Expected & suggested fix**: Record `cs.listSupplements(false)` into `this.reportedSupplements` right alongside `used-codesystem` at `expand.js:1418`.

---

### <a id="iss-31"></a>ISS-31: `validate.js` `checkCanonicalStatus*` misreads `ValueSet` wrapper (`!source.experimental`) and calls wrong helper on `CodeSystemProvider`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `056 + 076`
- **Location (`585781b4`)**:
  - `tx/workers/validate.js:81-93`: `checkCanonicalStatusFull` reads `!source.experimental` and `Extensions.readString(source, ...)` on a `ValueSet` wrapper (`this.valueSet`) without unwrapping `source.jsonObj`, so `source.experimental` is always `undefined` and `MSG_EXPERIMENTAL` fires spuriously even when the ValueSet is `experimental: true`.
  - `tx/workers/validate.js:635, 919, 1004`: calls `this.checkCanonicalStatus(path, op, cs, this.valueSet)` instead of `this.checkCanonicalStatusCS(...)` on a `CodeSystemProvider` (`cs.status` is an `async` function, not a string), silently dropping `MSG_DRAFT_SRC_STATUS`, `MSG_RETIRED`, and `MSG_EXPERIMENTAL` in `compose.exclude` (`919`), stored expansions (`1004`), and single-code lookup (`635`).
- **Minimal `curl` reproducers**:
  ```bash
  # (a) Experimental ValueSet referencing experimental CodeSystem -> spurious MSG_EXPERIMENTAL
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-exp","version":"1.0","status":"active","experimental":true,"compose":{"include":[{"system":"http://example.org/cs-exp"}]}}},{"name":"system","valueUri":"http://example.org/cs-exp"},{"name":"code","valueCode":"A"},{"name":"display","valueString":"Alpha"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-exp","version":"1.0","status":"active","experimental":true,"content":"complete","concept":[{"code":"A","display":"Alpha"}]}}]}'

  # (b) Active ValueSet excluding from draft CodeSystem -> MSG_DRAFT_SRC_STATUS silently dropped
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-exc-draft","version":"1.0","status":"active","compose":{"include":[{"system":"http://hl7.org/fhir/administrative-gender"}],"exclude":[{"system":"http://example.org/cs-draft","concept":[{"code":"B"}]}]}}},{"name":"system","valueUri":"http://hl7.org/fhir/administrative-gender"},{"name":"code","valueCode":"male"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-draft","version":"1.0","status":"draft","content":"complete","concept":[{"code":"A","display":"Alpha"},{"code":"B","display":"Beta"}]}}]}'
  ```
- **Observed (`585781b4`)**: (a) emits spurious `MSG_EXPERIMENTAL`; (b) omits `MSG_DRAFT_SRC_STATUS` completely (`issues` absent).
- **Expected & suggested fix**: Unwrap `const src = source?.jsonObj ?? source;` at `validate.js:81`, and replace `checkCanonicalStatus` with `checkCanonicalStatusCS` at `validate.js:635, 919, 1004`.

---

### <a id="iss-32"></a>ISS-32: `worker.js` `checkVersion` interpolates literal `'null'` on versionless CodeSystems and appends duplicate identical `VALUESET_VERSION_CHECK` issues

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/worker.js:1308, 1311`) | **Ledger ref**: `080 + audit`
- **Location (`585781b4`)**: `tx/workers/worker.js:1297-1313` (line `1303`: `[url, version, t.version]` when `version === null`; line `1305`: `op.addIssue(issue)` with `ifNotDuplicate = false`, invoked twice per `$validate-code` from `validate.js:834` and `1249`)
- **Minimal `curl` reproducers**:
  ```bash
  # (a) Versionless CodeSystem failing check-system-version -> literal "version 'null'"
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/ver-null","status":"active","compose":{"include":[{"system":"http://example.org/cs/ver-null"}]}}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs/ver-null","status":"active","content":"complete","concept":[{"code":"A","display":"Alpha"}]}},{"name":"check-system-version","valueCanonical":"http://example.org/cs/ver-null|3.0.0"}]}'

  # (b) $validate-code with conflicting force/check-system-version -> 2 identical VALUESET_VERSION_CHECK issues
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-ver","status":"active","compose":{"include":[{"system":"http://example.org/cs-ver","version":"1.0.0","concept":[{"code":"A"}]}]}}},{"name":"system","valueUri":"http://example.org/cs-ver"},{"name":"code","valueCode":"B"},{"name":"force-system-version","valueCanonical":"http://example.org/cs-ver|2.0.0"},{"name":"check-system-version","valueCanonical":"http://example.org/cs-ver|1.0.0"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-ver","version":"1.0.0","status":"active","content":"complete","concept":[{"code":"A","display":"Alpha"},{"code":"B","display":"Beta"}]}},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-ver","version":"2.0.0","status":"active","content":"complete","concept":[{"code":"A","display":"Alpha"},{"code":"B","display":"Beta"}]}}]}'
  ```
- **Observed (`585781b4`)**: (a) **HTTP 400**: `"The version 'null' is not allowed for system ..."`; (b) **HTTP 200** (`result: false`) with two byte-identical `VALUESET_VERSION_CHECK` error entries in `issues.issue`.
- **Expected & suggested fix**: Pass `version || ''` (or a versionless message) at `worker.js:1303` and call `op.addIssueIfNew(issue)` (or `op.addIssue(issue, true)`) at `worker.js:1305`.

---

### <a id="iss-33"></a>ISS-33: `validate.js` repeats valid display choices 2×–3× on `abstract=false` or `compose.exclude`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `053a + 064`
- **Location (`585781b4`)**: `tx/workers/validate.js:923, 1151-1155, 1338`; `tx/library/designations.js:490-524`
- **Root cause**: `check()` / `checkConceptSet()` appends displays into `list` before rejecting an abstract code (`abstract=false`) or checking `compose.exclude` (which populates `list` again). On fallback, `validate.js:1338` calls `listDisplaysFromCodeSystem(list, ...)` without `list.clear()`, duplicating every display choice 2× or 3×.
- **Minimal `curl` reproducers**:
  ```bash
  # (a) abstract=false -> 4 choices instead of 2 (2x)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/CodeSystem/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cs-abs"},{"name":"code","valueCode":"B"},{"name":"display","valueString":"Wrong"},{"name":"abstract","valueBoolean":false},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-abs","version":"1.0","status":"active","content":"complete","property":[{"code":"notSelectable","uri":"http://hl7.org/fhir/concept-properties#notSelectable","type":"boolean"}],"concept":[{"code":"B","display":"Beta Root","designation":[{"language":"fr","value":"Racine Beta"}],"property":[{"code":"notSelectable","valueBoolean":true}]}]}}]}'

  # (b) compose.exclude -> 6 choices instead of 2 (3x)
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-exc","status":"active","compose":{"include":[{"system":"http://example.org/cs-abs"}],"exclude":[{"system":"http://example.org/cs-abs","concept":[{"code":"B"}]}]}}},{"name":"system","valueUri":"http://example.org/cs-abs"},{"name":"code","valueCode":"B"},{"name":"display","valueString":"Wrong"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-abs","version":"1.0","status":"active","content":"complete","property":[{"code":"notSelectable","uri":"http://hl7.org/fhir/concept-properties#notSelectable","type":"boolean"}],"concept":[{"code":"B","display":"Beta Root","designation":[{"language":"fr","value":"Racine Beta"}],"property":[{"code":"notSelectable","valueBoolean":true}]}]}}]}'
  ```
- **Observed (`585781b4`)**: (a) `"Valid display is one of 4 choices: 'Beta Root', 'Racine Beta' (fr), 'Beta Root' or 'Racine Beta' (fr) ..."`; (b) `"Valid display is one of 6 choices: ..."` (each repeated 3×).
- **Expected & suggested fix**: Call `list.clear()` before `validate.js:1338` (skipping display collection during `compose.exclude`) or deduplicate in `Designations.present()`.

---

### <a id="iss-34"></a>ISS-34: `i18nsupport.js` runs `.replaceAll("''", "'")` *after* `_substituteParameters`, mangling displays starting with `'`

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `065`
- **Location (`585781b4`)**: `library/i18n/i18nsupport.js:146, 170, 282`
- **Root cause**: `I18nSupport` unescapes ICU MessageFormat `''` → `'` *after* substituting `{0}`/`{1}`/`{2}` arguments. When a display begins with `'` (e.g. Dutch SNOMED `'release' van contractuur`), quoting it yields `''release' van contractuur'` and `.replaceAll("''", "'")` strips the opening quote into unbalanced `'release' van contractuur'`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/CodeSystem/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cs-quote"},{"name":"code","valueCode":"Q1"},{"name":"display","valueString":"Wrong"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-quote","version":"1.0","status":"active","content":"complete","language":"nl","concept":[{"code":"Q1","display":"\u0027release\u0027 van contractuur"}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200**: `message` reads `"Valid display is 'release' van contractuur' (nl)"` (missing opening quote).
- **Expected & suggested fix**: Unescape `''` → `'` on the template *before* substituting parameters: `this._substituteParameters(message.trim().replaceAll("''", "'"), parameters)`.

---

### <a id="iss-35"></a>ISS-35: `$subsumes` omits `Wrong_type_for_resource_expected` on non-`Parameters` JSON POST bodies

- **PR #489 (`fec10d4a`)**: Still open | **Ledger ref**: `077`
- **Location (`585781b4`)**: `tx/workers/subsumes.js:217-229` (`parseParameters`)
- **Root cause**: Unlike `$lookup`, `parseParameters` does not reject a JSON body carrying a non-`Parameters` `resourceType` (such as `Bundle`), instead falling through to `"Must provide either codingA and codingB..."`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/CodeSystem/\$subsumes" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Bundle","id":"wrong-rt"}'
  ```
- **Observed (`585781b4`)**: **HTTP 400** (`"Must provide either codingA and codingB, or codeA and codeB with system"`, no `operationoutcome-message-id`).
- **Expected & suggested fix**: Reject `req.body?.resourceType && req.body.resourceType !== 'Parameters'` at `subsumes.js:220` with HTTP `400` and `operationoutcome-message-id: "Wrong_type_for_resource_expected"`.

---

### <a id="iss-36"></a>ISS-36: Classic SNOMED SCG `_isPreferredSynonym` ignores `K.usRefset`, picking en-GB over en-US in `normalForm` display

- **PR #489 (`fec10d4a`)**: **Already fixed on `sqlite-v2`** (`tx/sqlite-v2/sct-native.js:163-174`); classic `tx/sct/expressions.js` still open | **Ledger ref**: `073`
- **Requires**: Loaded SNOMED CT International edition (`http://snomed.info/sct`)
- **Location (`585781b4`)**: `tx/sct/expressions.js:2412-2434` (`_displayConstants` computes `K.usRefset` at `2416`, never checked in `_isPreferredSynonym` at `2429-2432`)
- **Root cause**: `_isPreferredSynonym()` returns `true` for the first preferred synonym in *any* language refset, picking GB English (`oesophagogastric`) over US English (`esophagogastric`) and contradicting single-concept `$validate-code` on the same server.
- **Minimal `curl` reproducer**:
  ```bash
  # Repro (SCG): returns en-GB "oesophagogastric"
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/CodeSystem/\$validate-code" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://snomed.info/sct"},{"name":"code","valueCode":"44054006+440501006"}]}'

  # Control (single code 440501006): returns en-US "esophagogastric"
  curl -s -w "\nHTTP %{http_code}\n" "$R4/CodeSystem/\$validate-code?url=http%3A%2F%2Fsnomed.info%2Fsct&code=440501006"
  ```
- **Observed (`585781b4`)**: SCG returns `"oesophagogastric"` (en-GB), whereas single-code `$validate-code` returns `"esophagogastric"` (en-US).
- **Expected & suggested fix**: Check `K.usRefset` inside `_isPreferredSynonym()` (matching `tx/sqlite-v2/sct-native.js:172`).

---

### <a id="iss-37"></a>ISS-37: `expand.js` `listDisplaysFromIncludeConcept` adds a duplicate byte-identical `preferredForLanguage` designation

- **PR #489 (`fec10d4a`)**: Still open (`tx/workers/expand.js:302-313`) | **Ledger ref**: `066`
- **Location (`585781b4`)**: `tx/workers/expand.js:302-313`
- **Root cause**: When `compose.include.concept.display` repeats `CodeSystem.concept.display` and `displayLanguage` selects another language (e.g. `de`) with `includeDesignations=true`, `expand.js` emits the identical `{ use: preferredForLanguage, value: concept.display }` designation twice.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$expand" \
    -H 'Content-Type: application/fhir+json' \
    -d '{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://example.org/vs-desig","status":"active","compose":{"include":[{"system":"http://example.org/cs-desig","concept":[{"code":"C1","display":"Child One"}]}]}}},{"name":"includeDesignations","valueBoolean":true},{"name":"displayLanguage","valueCode":"de"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://example.org/cs-desig","version":"1.0","status":"active","content":"complete","concept":[{"code":"C1","display":"Child One","designation":[{"language":"de","value":"Kind Eins"}]}]}}]}'
  ```
- **Observed (`585781b4`)**: **HTTP 200** with `contains[0].designation` containing two byte-identical `preferredForLanguage` `"Child One"` entries.
- **Expected & suggested fix**: Deduplicate `(language, use, value)` entries in `Designations.addDesignation` or `listDisplaysFromIncludeConcept`.

---

## 6. XML Wire Format & HTTP Content Negotiation Bugs (Audited at `456744bf`)

### <a id="iss-38"></a>ISS-38: `POST /{ValueSet,CodeSystem}/$batch-validate-code` with `Content-Type: application/xml` crashes with HTTP 500

- **PR #489 (`7c27a3f3`)**: Still open | **Ledger ref**: `083`
- **Location (`456744bf`)**: `server.js:236-237`; `tx/tx.js:1169-1188`; `tx/workers/batch-validate.js:90-94`
- **Root cause**: `server.js:236-237` only registers `express.raw` for `application/fhir+json` and `application/fhir+xml` (omitting `application/xml` and `application/xml+fhir`). `tx/tx.js:1169-1188` accepts `application/xml` (bypassing HTTP 415), sees `req.body === undefined`, skips `xmlToResource()`, and passes `req.body === undefined` into `batch-validate.js:90-94`, crashing on `params.parameter`.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R4/ValueSet/\$batch-validate-code" \
    -H 'Content-Type: application/xml' -H 'Accept: application/fhir+xml' \
    -d '<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="validation"/><resource><Parameters><parameter><name value="url"/><valueUri value="http://hl7.org/fhir/ValueSet/administrative-gender"/></parameter><parameter><name value="system"/><valueUri value="http://hl7.org/fhir/administrative-gender"/></parameter><parameter><name value="code"/><valueCode value="male"/></parameter></Parameters></resource></parameter></Parameters>'
  ```
- **Observed (`456744bf`)**: **HTTP 500**: `"Cannot read properties of undefined (reading 'parameter')"`.
- **Expected & suggested fix**: Add `application/xml` and `application/xml+fhir` to `express.raw` in `server.js:237` (matching `tx/tx.js:1169-1172`), and validate `params?.parameter` in `batch-validate.js:90` with HTTP `400`.

---

### <a id="iss-39"></a>ISS-39: `POST /{Type}/_search` with XML `<Parameters>` body ignores parameters, corrupts `Bundle.link`, and crashes HTTP 500 on `application/xml`

- **PR #489 (`7c27a3f3`)**: Still open | **Ledger ref**: `084`
- **Location (`456744bf`)**: `tx/workers/search.js:67, 73, 383-388`; `server.js:237`; `tx/tx.js:1169-1188`
- **Root cause**: `SearchWorker.handle` (`search.js:67`) assigns `const params = req.method === 'POST' ? req.body : req.query;`, assuming a flat `{ key: value }` form-urlencoded object. When `application/fhir+xml` delivers a parsed `<Parameters>` resource (`{ resourceType: 'Parameters', parameter: [...] }`), every `Parameters.parameter` entry is ignored and `buildSearchBundle` (`search.js:384-388`) serializes `resourceType=Parameters&parameter=%5Bobject+Object%5D` into every `Bundle.link[].url`. When `Content-Type: application/xml` is sent, `req.body` is `undefined` (`server.js:237`), crashing `search.js:73` (`params._offset`) with HTTP 500.
- **Minimal `curl` reproducers**:
  ```bash
  # (a) application/fhir+xml <Parameters> -> ignores _count/url & corrupts Bundle.link
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$HOST/r3/ValueSet/_search" \
    -H 'Content-Type: application/fhir+xml' -H 'Accept: application/fhir+xml' \
    -d '<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="_count"/><valueString value="3"/></parameter><parameter><name value="url"/><valueString value="http://hl7.org/fhir/ValueSet/administrative-gender"/></parameter></Parameters>'

  # (b) application/xml -> HTTP 500 TypeError
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$HOST/r3/ValueSet/_search" \
    -H 'Content-Type: application/xml' -H 'Accept: application/fhir+xml' \
    -d '<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="_count"/><valueString value="4"/></parameter></Parameters>'
  ```
- **Observed (`456744bf`)**: (a) **HTTP 200** returning all ValueSets with `Bundle.link[].url` containing `resourceType=Parameters&parameter=%5Bobject+Object%5D`; (b) **HTTP 500**: `"Cannot read properties of undefined (reading '_offset')"`.
- **Expected & suggested fix**: Unpack `Parameters.parameter` into flat search params in `SearchWorker.handle` (and `buildSearchBundle`), or reject non-form bodies cleanly with HTTP `415`, and buffer `application/xml` in `server.js:237`.

---

### <a id="iss-40"></a>ISS-40: `POST` operations with `Content-Type: application/xml` silently skip XML body parsing, returning HTTP 400 missing-parameter

- **PR #489 (`7c27a3f3`)**: Still open | **Ledger ref**: `085`
- **Location (`456744bf`)**: `server.js:236-237`; `tx/tx.js:1169-1188`
- **Root cause**: `server.js:237` registers `express.raw` only for `application/fhir+xml`, not `application/xml` or `application/xml+fhir`. Because `tx/tx.js:1169-1172` explicitly allows `contentType.includes('application/xml')` and `application/xml+fhir`, the request bypasses HTTP `415`, sees `req.body === undefined`, skips `this.xmlToResource()`, and reaches every POST operation worker with an empty body (`$expand`, `$validate-code`, `$lookup`, `$subsumes`, `$translate`, `$compare`).
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -w "\nHTTP %{http_code}\n" -X POST "$R5/ValueSet/\$expand" \
    -H 'Content-Type: application/xml' -H 'Accept: application/fhir+xml' \
    -d '<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="url"/><valueUri value="http://hl7.org/fhir/ValueSet/administrative-gender"/></parameter></Parameters>'
  ```
- **Observed (`456744bf`)**: **HTTP 400**: `"Must provide either a ValueSet resource or a url parameter"` (despite a valid XML `<Parameters>` body).
- **Expected & suggested fix**: Register `['application/fhir+xml', 'application/xml', 'application/xml+fhir']` in `server.js:237` (and `application/json+fhir` in `server.js:236`) so all media types accepted by `tx/tx.js` are buffered and parsed.

---

### <a id="iss-41"></a>ISS-41: `Accept` header `q=` quality-factor inversion returns XML when JSON has higher `q=` weight

- **PR #489 (`7c27a3f3`)**: Still open | **Ledger ref**: `086`
- **Location (`456744bf`)**: `tx/tx.js:283-325` (`acceptsXml` / `acceptsJson`); `tx/tx.js:930-931, 973`
- **Root cause**: `acceptsXml(req)` uses naive substring checks (`_fmt.includes('application/fhir+xml')`, `_fmt.includes('application/xml+fhir')`, `_fmt.includes('application/xml')`) without parsing RFC 9110 `q=` quality factors, and `tx/tx.js:973` evaluates `else if (xmlFmt)` unconditionally before JSON.
- **Minimal `curl` reproducer**:
  ```bash
  curl -s -i "$HOST/r3/ValueSet/\$expand?url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender" \
    -H 'Accept: application/fhir+json;q=0.9, application/fhir+xml;q=0.5' | head -n 15
  ```
- **Observed (`456744bf`)**: **HTTP 200** with `Content-Type: application/fhir+xml` and XML body, ignoring `q=0.9 > q=0.5`.
- **Expected & suggested fix**: Parse media-range `q=` weights (RFC 9110 §12.5.1) in `tx/tx.js` and select the highest-weighted supported FHIR media type (`application/fhir+json`).

---

### <a id="iss-42"></a>ISS-42: STU3 `/r3/ConceptMap/$translate` drops `target.product[].code`

- **PR #489 (`7c27a3f3`)**: Still open | **Ledger ref**: `087`
- **Location (`456744bf`)**: `tx/xversion/xv-conceptmap.js:106-190`; `tx/workers/translate.js:619-631`
- **Root cause**: `conceptMapToR5` handles only R4 `target.product[].value` and never maps STU3 `target.product[].code`, so `$translate` emits a truncated `product` part containing only `{"name": "element", "valueUri": ...}` without `{"name": "concept", "valueCoding": ...}`.
- **Expected & suggested fix**: In `conceptMapToR5` for STU3 (`isR3Ver`), map `d.code` (+ `d.system`) onto R5 `valueCoding` so `$translate` emits the full `product` `element` + `concept` parts.
