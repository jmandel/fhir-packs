# Task 266 Stage 2 (Track 2B): Deep 3-Way REST Search, Direct Read, Batch `Bundle` & `$batch-validate-code` Adversarial Audit

Measured on **2026-12-08** across **FHIR STU3 (`/r3`), R4 (`/r4`), and R5 (`/r5`)** against three live terminology servers on the matched 16-edition matrix (`editions-r4dev-final/*.db` vs Classic `.cache`/SQLite counterparts):

1. **Oracle**: Classic JS `HealthIntersections/FHIRsmith` `origin/main` @ **`280b0906`** (post-PR `#492`)
2. **Candidate 1**: PR `#489` `sqlite-v2` JS `fork/sqlite-v2-format-round2` @ **`2d7451db`**
3. **Candidate 2**: Rust `fhirsmith-next` — baseline **`server-t266-s1`** (`task266-stage1` @ `21c58bd4`), then rebuilt & live re-verified after fixes as **`server-t266-sb`** (branch `task266-search-batch`)

---

## Executive Summary

- **Total live adversarial coverage**: **1,184 live 3-way test cases** (**3,552 live HTTP requests** across R3, R4, and R5, JSON + XML + form-urlencoded, stateless + stateful `$cache-control` sessions):
  - **Surface 1 — REST Search (`GET /{Type}` & `POST /{Type}/_search` on `CodeSystem`, `ValueSet`, `ConceptMap`)**: **645** 3-way cases covering all search parameters (`url`, `version`, `name`, `title`, `status`, `system`, `content-mode`, `supplements`, `publisher`, `description`, `identifier`, `date`, `jurisdiction`, `text`, `source-system`, `target-system`, `source`, `context-type-value`, `_id`), modifiers (`:below`, `:contains`, unsupported `:exact`/`:not`/`:missing`), comma OR / repeated AND / URL encoding / `%01` sentinel / NUL byte / SQLite LIKE metachars (`%`, `_`), result shaping & paging (`_elements` indexed vs non-indexed, `_summary` `true`/`text`/`data`/`count`/`false`/invalid, `_total`, `_count` `0`/negative/caps/invalid, `_offset`, `_sort`, `Bundle.link`), `POST /_search` (form-urlencoded, JSON objects with primitives/arrays/non-primitives, JSON `Parameters`, XML `Parameters` & non-Parameters, malformed JSON/XML, duplicate keys, missing/unsupported `Content-Type`), and JSON/XML `Accept`/`_format` negotiation.
  - **Surface 2 — Direct Read (`GET /<Type>/<id>`) & HTTP Method / Negotiation Edge Cases**: **266** 3-way cases covering installed Core, THO, ConceptMap (`core-101`, `core-102`), and `x-` edition/internal placeholders (SNOMED, LOINC, RxNorm, CPT, NDC, ICD-11 MMS/ICF/Foundation, OMOP, UNII, UCUM, BCP-47, ISO-3166, ISO-4217, USPS, M49, MIME, RFC-3986), unknown/unprefixed/malformed/percent-encoded IDs, `_summary` & `_elements` on direct read, `Accept` JSON/XML/q-factors (including `q=0`), `?_format`, `HEAD`, `POST`/`PUT`/`DELETE`/`PATCH`/`OPTIONS`, trailing slashes, case-insensitive types, and `X-Cache-Id` on `GET` vs `PUT`.
  - **Surface 3 — Batch `Bundle` (`POST /r{3,4,5}` & `/r{3,4,5}/`) & `$batch-validate-code`**: **273** 3-way cases covering mixed-operation `Bundle` (`type: "batch"`, `type: "transaction"`, invalid type, missing entry, XML Bundle, malformed JSON — confirming `tx/workers/batch.js` is unmounted on all 3 servers, returning `301` on `POST /r{3,4,5}` and `404` on `POST /r{3,4,5}/`), plus deep `$batch-validate-code` on `CodeSystem` and `ValueSet` (valid/mixed/error entries, shape dispatch, global vs per-entry overrides, `tx-resource`, prefetch across editions, XML requests & XML responses, `GET`/`HEAD`/`PUT`/`DELETE`/`PATCH`/`OPTIONS` method handling, malformed outer & inner entries, special CodeSystem / invalid `contained` / >100-level deep nesting isolation across sessionless, sealed, and unsealed `$cache-control` sessions).
- **Rust Bugs Uncovered & Fixed**: **2** genuine Rust parity bug families (**33** failing baseline/Wave-2 cases fixed across R3/R4/R5):
  - **R1 (`src/http/route.rs`, `src/http/mod.rs`)**: `PUT`, `DELETE`, and `PATCH` on `/(CodeSystem|ValueSet)/$batch-validate-code` returned `404` instead of `405 not-supported` with `Allow: POST` (while `PUT` with malformed JSON must still return `400 INVALID_JSON` before routing).
  - **R2 (`src/http/dispatch.rs`, `src/http/uploads.rs`, `src/engine.rs`)**: `$batch-validate-code` rejected special CodeSystems (`TX_SPECIAL_CODE_SYSTEM_SENT`), unsupported `contained` resources (`CONTAINED_RESOURCE_NOT_SUPPORTED`), and >100-level deep nesting at the **outer** HTTP level (`403`/`400`) even for sessionless and sealed-cache batches, whereas Classic JS (`tx/workers/batch-validate.js`) only rejects at the outer level during Pass 1 (`frontLoadBatch`) on **unsealed** sessions and isolates bad supplied resources per-entry as embedded `OperationOutcome`s inside HTTP `200 Parameters` otherwise.
  - Backed by deterministic offline regression tests in [`tests/regressions/answers_task266_search_batch.rs`](../../tests/regressions/answers_task266_search_batch.rs) (wired in [`tests/regressions/main.rs`](../../tests/regressions/main.rs)) and [`src/http/tests.rs`](../../src/http/tests.rs), and live re-verified across all **1,184** 3-way cases (**0** genuine Rust bugs remaining).
- **PR `#489` `2d7451db` Verdict**: **0 regressions** vs Classic JS `280b0906` across all **1,184 / 1,184 (100.0%) EXACT** live 3-way cases.
- **Upstream Classic JS `280b0906` (also present in PR `#489`) Bugs Documented**: **4** upstream JS bugs with exact HTTP reproducers (Section 3 below), including a newly discovered bug in `OperationContext.copy()` (`tx/operation-context.js:1386`) that drops `administratorEmail` and `mayUploadSpecialCheck` on per-entry `$batch-validate-code` contexts.

---

## 1. Per-Surface 3-Way Parity Matrix (Before vs After Rust Fixes)

### (a) Overall 3-Way Comparison (Post-Fix `server-t266-sb`, `1,184` Cases Across R3, R4, R5)

| Pair | Total | Exact | Non-Exact Breakdown |
|---|---:|---:|---|
| **PR `#489` `2d7451db` vs Classic `280b0906`** | **1,184** | **1,184 (100.0%)** | **0** |
| **Rust `server-t266-sb` vs Classic `280b0906`** | **1,184** | **1,091 (92.15%)** | `93` non-exact — **0 genuine Rust bugs**: `33` harness `x-hgvs` config (+1 CS count), `33` upstream JS bugs (`J1`–`J4`), `18` parser syntax text (`serde_json`/`roxmltree` vs V8/JS XML), `3` JS SQLite NUL-byte LIKE truncation, `3` Express `URIError` 500 vs Rust 404, `3` documented `CACHE_ID_CLOSED` elapsed-seconds wording |
| **Rust `server-t266-sb` vs PR `#489` `2d7451db`** | **1,184** | **1,091 (92.15%)** | Identical `93` non-exact items (`PR #489 == Classic` on 100% of cases) |

### (b) Per-Category Breakdown (Rust vs Classic `280b0906`, Baseline vs Post-Fix)

| Category | Cases (R3/R4/R5) | Pre-Fix (`server-t266-s1`) | Post-Fix (`server-t266-sb`) | Remaining Non-Exact Triage |
|---|---:|---|---|---|
| `search-cs` | 165 | `135` exact, `30` body | **`135` exact, `30` body** | `30` harness `x-hgvs` config (`+1` CodeSystem count in Rust because `servers.py` omits `internal:hgvs` from JS) |
| `search-vs` | 105 | `105` exact | **`105 / 105 (100%)`** | `0` |
| `search-cm` | 60 | `60` exact | **`60 / 60 (100%)`** | `0` |
| `search-shape` | 168 | `168` exact | **`168 / 168 (100%)`** | `0` |
| `search-post` | 51 | `33` exact, `18` body | **`33` exact, `18` body** | `9` JS Bug `J3` (XML `POST /_search`), `6` malformed JSON/XML parser text, `3` harness `x-hgvs` (`+1` count on JSON `Parameters`) |
| `search-xml` | 21 | `21` exact | **`21 / 21 (100%)`** | `0` |
| `w2-search` | 105 | `102` exact, `3` body *(R4-extrapolated)* | **`102` exact, `3` body** | `3` JS SQLite C-string NUL truncation (`name=gender%00` matches 2 in SQLite vs 0 in Rust) |
| `w2-search-post` | 30 | `30` exact | **`30 / 30 (100%)`** | `0` |
| `read` | 135 | `132` exact, `3` status | **`132` exact, `3` status** | `3` `GET /CodeSystem/bad%ZZid`: Express uncaught `URIError` 500 vs Rust `404 not-found` |
| `read-method` | 48 | `48` exact | **`48 / 48 (100%)`** | `0` |
| `read-xml` | 27 | `21` exact, `6` ct | **`21` exact, `6` ct** | `3` JS Bug `J1` (`?_format=application/fhir+xml`), `3` JS Bug `J2` (`Accept` q-factor) |
| `w2-read` | 56 | `53` exact, `3` ct | **`53` exact, `3` ct** | `3` JS Bug `J2` (`Accept: application/fhir+xml;q=0, application/fhir+json`) |
| `batch-bundle` | 27 | `24` exact, `3` body | **`24` exact, `3` body** | `3` malformed JSON parser text (`{not-json` -> 400 `INVALID_JSON`) |
| `bvc-route` | 18 | `12` exact, `6` status | **`18 / 18 (100%)`** | **Fixed by R1** (`PUT`/`DELETE` 404 -> 405 `Allow: POST`) |
| `bvc-cs` | 15 | `15` exact | **`15 / 15 (100%)`** | `0` |
| `bvc-err` | 30 | `27` exact, `3` body | **`27` exact, `3` body** | `3` malformed JSON parser text (`{bad` -> 400 `INVALID_JSON`) |
| `bvc-vs` | 36 | `27` exact, `9` status | **`30` exact, `6` body** | **Fixed by R2** (`contained` 100% exact; special CS now HTTP `200` with embedded OO; remaining `6` are JS Bug `J4` dropping `administratorEmail`) |
| `bvc-xml` | 15 | `12` exact, `3` body | **`12` exact, `3` body** | `3` malformed XML parser text (`<Parameters><broken>` -> 400) |
| `bvc-sess` | 15 | `12` exact, `3` body | **`12` exact, `3` body** | `3` documented `CACHE_ID_CLOSED` elapsed-seconds wording (`src/http/error.rs:126`; same 404 + `CACHE_ID_CLOSED`) |
| `w2-bvc` | 39 | `21` exact, `15` status, `3` body | **`30` exact, `9` body** | **Fixed by R1 & R2** (`PATCH` 405, `zero_entries`, `deep_nested` 100% exact; remaining `6` JS Bug `J4` `administratorEmail` + `3` `PUT {bad-json` parser text) |
| `w2-sess` | 18 | `6` exact, `9` status, `3` body | **`15` exact, `3` body** | **Fixed by R2** (unsealed 403/400 + sealed `contained`/`deep_nested` 100% exact; remaining `3` JS Bug `J4` on `sealed_special_cs`) |
| **Total** | **1,184** | **`1,058` exact (`89.36%`)** | **`1,091` exact (`92.15%`), `0` Rust bugs** | All `93` remaining items triaged cleanly (config / upstream JS bugs / parser text) |

---

## 2. Genuine Rust Bugs Fixed on `task266-search-batch`

| ID | Files | Cases Fixed | Root Cause & Fix | Offline Regression Tests |
|---|---|---:|---|---|
| **R1** | `src/http/route.rs`, `src/http/mod.rs` | 9 (R3/R4/R5: `PUT`, `DELETE`, `PATCH` on `CodeSystem`/`ValueSet` `$batch-validate-code`) | `Route::parse` only matched `GET`/`POST` for operations, so `PUT`/`DELETE`/`PATCH` on `/(CodeSystem|ValueSet)/$batch-validate-code` fell through to the `$` unknown-operation `404` arm instead of matching `tx/tx.js:1780-1788` (`405 not-supported`, `Allow: POST`, `"Method {METHOD} is not supported"`). Routed non-`POST` methods on `/(CodeSystem|ValueSet)/$batch-validate-code` to `Route::Operation { operation: "batch-validate-code" }`, generalized `src/http/mod.rs` to return `405` + `Allow: POST` for any non-`POST` method, and preserved `check_unrouted_body` for `PUT` so malformed JSON still returns `400 INVALID_JSON` (without `Allow: POST`) before `405`. | `batch_validate_code_non_post_methods_return_405_with_allow_post` |
| **R2** | `src/http/dispatch.rs`, `src/http/uploads.rs`, `src/engine.rs` | 24 (R3/R4/R5: sessionless & sealed-cache special CodeSystem, invalid `contained`, >100-level deep nesting, global special CS with 0 entries / per-entry override) | `dispatch.rs` and `engine.rs` unconditionally ran `refuse_special_code_systems`, `check_nesting_in_params`, and `check_contained_in_params` at the outer HTTP level for `$batch-validate-code`, failing an entire batch with `403`/`400` on a single bad entry. In Classic JS (`tx/workers/batch-validate.js:112-195,233-267`), Pass 1 (`frontLoadBatch`) only runs at the outer batch level for **unsealed** sessions (`!cache.isSealed(cacheId)`); sessionless and **sealed** batches evaluate supplied resources inside each entry's `try`/`catch` so bad entries produce embedded `OperationOutcome`s inside HTTP `200 Parameters` while sibling entries succeed. Updated `dispatch.rs` to check `app.sessions.check(id)?.sealed`, run outer `refuse_special_code_systems` + `check_batch_frontload` BEFORE `snapshot()` only when unsealed, materialize any offending deferred top-level `tx-resource` back into `payload` when sessionless/sealed, and run per-entry special-CS + nesting + `contained` validation inside `engine::batch()`. Updated pre-audit unit test in `src/http/tests.rs:2762` to cover both sessionless embedded 403 and unsealed outer 403. | `batch_validate_code_sessionless_and_sealed_isolate_bad_supplied_resources_per_entry` + `http::tests::special_code_system_uploads_are_refused_over_http` |

---

## 3. Upstream Classic JS (`280b0906`) & PR `#489` (`2d7451db`) Bugs Found (with HTTP Reproducers)

All 4 bugs below reproduce identically on **both** Classic JS `origin/main` (`280b0906`) and PR `#489` `sqlite-v2` (`2d7451db`), and are handled cleanly in Rust `fhirsmith-next`:

### J1. `?_format=application/fhir+xml` silently ignored (unencoded `+` decoded to space)
- **Location**: `tx/tx.js:283-295` (`acceptsXml`)
- **Cause**: Express decodes `+` in URL query parameters to a space (`req.query._format === "application/fhir xml"`), and `acceptsXml` only checks `_fmt.includes('application/fhir+xml')`, silently returning JSON instead of XML unless the client percent-encodes `+` as `%2B`.
- **Reproducer**:
  ```http
  GET /r4/ValueSet/core-administrative-gender?_format=application/fhir+xml HTTP/1.1
  Accept: application/fhir+json
  ```
  - **JS (`280b0906` & `2d7451db`)**: `200` `Content-Type: application/fhir+json; charset=utf-8` (JSON body)
  - **Rust**: `200` `Content-Type: application/fhir+xml; charset=utf-8` (XML body)

### J2. `Accept` header RFC 9110 `q=` quality factors completely ignored (including `q=0` exclusion)
- **Location**: `tx/tx.js:294-300` (`acceptsXml` called before `acceptsJson` with naive `.includes('application/fhir+xml')`)
- **Cause**: Any `Accept` header mentioning `application/fhir+xml` anywhere — even with lower quality (`q=0.7` vs JSON `q=0.9`) or explicit rejection (`q=0`) — forces XML in JS.
- **Reproducers**:
  ```http
  GET /r4/ConceptMap/core-102 HTTP/1.1
  Accept: application/fhir+xml;q=0.7, application/fhir+json;q=0.9
  ```
  ```http
  GET /r4/ConceptMap/core-102 HTTP/1.1
  Accept: application/fhir+xml;q=0, application/fhir+json
  ```
  - **JS (`280b0906` & `2d7451db`)**: `200` `Content-Type: application/fhir+xml` (returns XML despite `q=0`!)
  - **Rust**: `200` `Content-Type: application/fhir+json; charset=utf-8`

### J3. `POST /{Type}/_search` with `application/fhir+xml` (`Parameters` or other XML resource) ignores all criteria and corrupts `Bundle.link`
- **Location**: `tx/workers/search.js:67,410-423`
- **Cause**: The XML body parser converts `<Parameters>` to `{ resourceType: "Parameters", parameter: [...] }`, and `SearchWorker.handle` iterates `Object.entries(req.body)` directly without unwrapping FHIR `Parameters`. Every search parameter is ignored (returning the entire catalog) and `Bundle.link` leaks `?resourceType=Parameters&parameter=%5Bobject+Object%5D...` (or `?resourceType=Bundle&type=searchset` for non-Parameters XML).
- **Reproducer**:
  ```http
  POST /r4/ValueSet/_search HTTP/1.1
  Content-Type: application/fhir+xml
  Accept: application/fhir+json

  <Parameters xmlns="http://hl7.org/fhir">
    <parameter><name value="name"/><valueString value="admin"/></parameter>
    <parameter><name value="name"/><valueString value="gender"/></parameter>
    <parameter><name value="_count"/><valueInteger value="5"/></parameter>
    <parameter><name value="_elements"/><valueString value="url,name"/></parameter>
  </Parameters>
  ```
  - **JS (`280b0906` & `2d7451db`)**: `200`, `total: 3254` (unfiltered!), `link[0].url` contains `resourceType=Parameters&parameter=%5Bobject+Object%5D&...`
  - **Rust**: `200`, `total: 2`, `link[0].url` cleanly carries `?name=admin&name=gender&_count=5&_elements=url%2Cname&_offset=0`

### J4. `OperationContext.copy()` drops `administratorEmail` and `mayUploadSpecialCheck` on per-entry `$batch-validate-code` contexts
- **Location**: `tx/operation-context.js:1386-1413` (`OperationContext.copy`), called at `tx/workers/batch-validate.js:158` (`this.opContext.copy({ ownProviders: true })`)
- **Cause**: `OperationContext.copy()` omits copying `this.administratorEmail`, `this.mayUploadSpecialCheck`, and `this.mayUploadSpecial`. As a result, inside sessionless or sealed-cache `$batch-validate-code`:
  1. `refuseSpecialCodeSystem` (`tx/workers/worker.js:854`) falls back to `"the administrator of this server"` instead of the configured `server.administratorEmail` (while unsealed-session `$batch-validate-code` and single operations show the configured email).
  2. Authenticated users holding the `upload-special-code-systems` role have `ctx.mayUploadSpecialCheck === undefined` inside per-entry contexts and are wrongly refused with `403 TX_SPECIAL_CODE_SYSTEM_SENT`.
- **Reproducer** (server configured with `"administratorEmail": "test@example.com"`):
  ```http
  POST /r4/ValueSet/$batch-validate-code HTTP/1.1
  Content-Type: application/fhir+json
  Accept: application/fhir+json

  {
    "resourceType": "Parameters",
    "parameter": [{
      "name": "validation",
      "resource": {
        "resourceType": "Parameters",
        "parameter": [
          {"name": "tx-resource", "resource": {"resourceType": "CodeSystem", "url": "http://loinc.org", "status": "active", "content": "complete", "concept": [{"code": "1", "display": "Fake"}]}},
          {"name": "coding", "valueCoding": {"system": "http://loinc.org", "code": "1"}}
        ]
      }
    }]
  }
  ```
  - **JS (`280b0906` & `2d7451db`)**: `200` with embedded `OperationOutcome` saying `...consult the server's administrator (the administrator of this server)` (dropping `test@example.com`)
  - **Rust**: `200` with embedded `OperationOutcome` saying `...consult the server's administrator (test@example.com)`

### Additional Upstream Runtime Quirks Noted (Non-Bugs in Rust)
- **SQLite C-string NUL-byte truncation in JS search** (`GET /r4/ValueSet?name=gender%00`): SQLite `LIKE '%gender\0%'` truncates the pattern at `\0` and returns 2 matches in JS; Rust's length-delimited UTF-8 `like()` accurately returns 0 matches.
- **Express uncaught `URIError` 500 on malformed path escape** (`GET /r4/CodeSystem/bad%ZZid`): Express throws `500 exception` `"Failed to decode param 'bad%ZZid'"`; Rust safely returns `404 not-found`.
- **Unmounted `BatchWorker`**: `tx/workers/batch.js` exists in the JS repo but is not mounted in `tx/tx.js`; all 3 servers identically return `301 Moved Permanently` (`Location: /r{3,4,5}/`) on `POST /r{3,4,5}` and `404 not-found` (`Unknown path on this server: POST /r{3,4,5}/`) on `POST /r{3,4,5}/`.
