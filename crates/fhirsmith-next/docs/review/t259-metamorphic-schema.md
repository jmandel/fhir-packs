# Task 259 Track 5 — Expanded Oracle-Free Metamorphic Tester & HL7 FHIR Schema Output Validation

- **Base commit**: `101668c` (`main`)
- **Live Rust server tested**: `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task147/server-t258` on `editions-r4dev-final/` (33 `tx-terminology/1` editions + R3/R4/R5/R6 core + THO 7.5.0 + UCUM/BCP-47/media-types + `$closure` enabled)
- **Live JS reference tested**: `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task204/js` (`1add6c51`, serving `/r3`, `/r4`, `/r5` with core + THO + UCUM + internal registries + `$closure` enabled)
- **HL7 FHIR Validator**: `validator_cli.jar` v7.0.6 (`-version 3.0` / `4.0` / `5.0`, `-tx n/a`, `-allow-example-urls true`)

## Executive Summary

1. **Expanded `crates/tx-fuzz/src/metamorphic.rs` from 5 to 9 oracle-free algebraic invariants** (plus full `/r6` support across `metamorphic.rs`, `xml_cmp.rs`, and `main.rs`, and 4 new deterministic unit test suites in `tx-fuzz`):
   - **Invariant 6 (`batch`)**: `$batch-validate-code` entry `i` == standalone `$validate-code` across `CodeSystem` and `ValueSet` endpoints and R3/R4/R5/R6.
   - **Invariant 7 (`encoding`)**: 4-way `GET` == `POST` JSON (`application/fhir+json`) == `POST` `application/x-www-form-urlencoded` == `POST` XML (`application/fhir+xml`) across `$lookup`, `$validate-code`, `$expand`, `$subsumes`, `$translate`, and GET/POST `_search` across R3/R4/R5/R6.
   - **Invariant 8 (`algebra`)**: ValueSet compose set algebra (`expand(A ∪ B) == expand(A) ∪ expand(B)`, `expand(A \ B) == expand(A) \ expand(B)`, `expand(A ∩ B) == expand(A) ∩ expand(B)`, and `validate(A ∩ B, x) == validate(A, x) ∧ validate(B, x)`) across explicit includes/excludes, property/regex/hierarchy filters, multi-parent diamond DAGs, multi-system `valueSet` imports, VCL implicit ValueSets, THO hierarchies, SNOMED CT ECL (`OR` / `MINUS` / `AND` + compose), and R6 nested `filter.filter`.
   - **Invariant 9 (`closure_order`)**: `$closure` batching-order invariance comparing one-by-one, single-batch, randomly shuffled variable-sized batches, reverse one-by-one, and incremental delta union across THO hierarchies, SNOMED CT hierarchies (with duplicates), and multi-system inputs across R3/R4/R5/R6.
2. **Live Metamorphic Run (`seed=20261207`, `scale=2`, R3/R4/R5/R6, 13 sampled editions)**:
   - **4,292 / 4,312 checks passed (99.54%)**, **20 failed**, **0 Rust-only bugs**.
   - All 4 new invariants passed **100%** (**181 / 181 checks**, including 250+ individual batch-entry comparisons, 400 encoding requests, and 45 five-way compose algebra suites).
   - All 20 failures are a single known shared upstream behavior (`pg-{r3,r4,r5,r6}-inline-text-filter-*`, 15/15 R3/R4/R5 live-verified `[SHARED-RUST+JS]`, 5 identical R6): upstream JS `tx/workers/expand.js:1548-1552` (A9) intentionally calls `this.noTotal()` when a text `filter` is combined with `count > 0`.
3. **HL7 FHIR Schema / StructureDefinition Validation (`tools/schema_validate_outputs.py`)**:
   - Validated **252 real Rust server outputs** (42 cases × JSON & XML × R3/R4/R5) alongside **222 live JS outputs** (37 cases × JSON & XML × R3/R4/R5) with `validator_cli.jar` 7.0.6.
   - **216 / 252 Rust files (85.7%) had 0 `severity=error` issues**, including **100% clean (0 errors)** across `CodeSystem/read` (6/6), `ValueSet/read` (6/6), `ConceptMap/$closure` (6/6), `OperationOutcome/error` (36/36), `Parameters/$batch-validate-code` (12/12), `Parameters/$lookup` (36/36), `Parameters/$subsumes` (12/12), `Parameters/$translate` (12/12), and `Parameters/$validate-code` (30/30).
   - **0 Rust-only schema violations** and **0 XML serialization / XSD element-ordering errors** across all 126 Rust XML outputs.
   - All 36 Rust files with validator errors reproduce **identically on upstream JS FHIRsmith (`1add6c51`)** across 5 documented shared upstream quirks. On STU3 `CapabilityStatement`, Rust is strictly more schema-compliant than JS (Rust emits required `acceptUnknown`, whereas JS omits it and triggers an extra JS-only error).
   - Because **0 Rust-only bugs** were found in either suite, no production Rust server source changes or `tests/answers_task259_metamorphic.rs` workarounds were needed.

---

## Part 1 — Expanded Oracle-Free Metamorphic Suite (`tx-fuzz metamorphic`)

### Live Run Summary

Command:
```bash
tx-fuzz metamorphic \
  --rust-url http://127.0.0.1:19611 \
  --js-url http://127.0.0.1:19612 \
  --releases r3,r4,r5,r6 \
  --scale 2 --seed 20261207 --concurrency 8
```

Elapsed: `23.3s` | Overall: **4,292 / 4,312 passed (99.54%)**, **20 failed**, **0 Rust-only**.

| Invariant | Total | Passed | Failed | Rust-Only | Shared Rust+JS | Unchecked (R6) |
|---|---:|---:|---:|---:|---:|---:|
| 1. Paging Stitch Invariant (`paging`) | 884 | 864 | 20 | 0 | 15 | 5 |
| 2. `$expand` <-> `$validate-code` Round-Trip (`roundtrip`) | 1,720 | 1,720 | 0 | 0 | 0 | 0 |
| 3. `$subsumes` Algebraic Laws + `is-a` Agreement (`subsumes`) | 1,178 | 1,178 | 0 | 0 | 0 | 0 |
| 4. JSON <-> XML Semantic Equivalence (`xml`) | 204 | 204 | 0 | 0 | 0 | 0 |
| 5. Determinism & Cross-Release/Session Isolation (`determinism`) | 145 | 145 | 0 | 0 | 0 | 0 |
| **6. `$batch-validate-code` <-> `$validate-code` (`batch`)** | **20** | **20** | **0** | **0** | **0** | **0** |
| **7. GET / JSON / Form / XML Encoding Equivalence (`encoding`)** | **100** | **100** | **0** | **0** | **0** | **0** |
| **8. ValueSet Compose Set Algebra (`algebra`)** | **45** | **45** | **0** | **0** | **0** | **0** |
| **9. `$closure` Batching-Order Invariance (`closure_order`)** | **16** | **16** | **0** | **0** | **0** | **0** |
| **Total** | **4,312** | **4,292** | **20** | **0** | **15** | **5** |

### Coverage of the 4 New Invariants

1. **Batch vs Single Equivalence (`batch`, 20 multi-entry batch suites across R3/R4/R5/R6)**:
   - `cs_code_only_inherited`: `CodeSystem/$batch-validate-code` fast path (`code_only`) with inherited top-level `url` and per-entry overrides (core + UCUM).
   - `cs_code_only_multi_term`: Multi-terminology `CodeSystem` prefetch fast path spanning core, UCUM, BCP-47, ISO 3166, THO `v3-ActCode`, SNOMED CT, LOINC, RxNorm, and ICD-11 MMS (valid + invalid codes).
   - `cs_rich_mixed`: `coding`, `codeableConcept`, duplicate codes in the same batch with conflicting display expectations (cache anti-bleed), inline `tx-resource` CodeSystems (flat, inactive, abstract, multilang `de`), unknown system, and error `OperationOutcome` entries (missing `code`).
   - `vs_inherited_url`: `ValueSet/$batch-validate-code` with top-level `url` + `lenient-display-validation=true`, per-entry `url` overrides (`observation-status`, `ucum-common`), local `lenient-display-validation=false` override, and multi-coding `CodeableConcept`.
   - `vs_inline_vcl_ecl`: Shared top-level `tx-resource`, inline compose filters/excludes, `activeOnly=false`/`true`, hierarchy `is-a`, VCL implicit ValueSet URLs, SNOMED ECL ValueSets, unknown ValueSet error entries, and scaled shuffled duplicates.
2. **Encoding Equivalence (`encoding`, 100 4-way cases = 400 HTTP requests across R3/R4/R5/R6)**:
   - Sends identical parameter sets via `GET`, `POST application/fhir+json`, `POST application/x-www-form-urlencoded`, and `POST application/fhir+xml` (with `Accept: application/fhir+xml` + full `roxmltree`/XSD-order validation), asserting identical HTTP status, `Content-Type` family, and canonicalized JSON across:
     - `CodeSystem/$lookup` (core, UCUM `kg/m2`, BCP-47 `en-US`, THO `v3-ActCode` repeated `property=display&property=parent`, SNOMED, LOINC, ICD-11, and unknown-code error).
     - `CodeSystem/$validate-code` (valid, wrong display, UCUM special chars `10*3/uL`, RxNorm).
     - `ValueSet/$validate-code` (valid, invalid, VCL implicit URL, unknown ValueSet error).
     - `ValueSet/$expand` (core `includeDesignations`, paged UCUM `offset`/`count`/`activeOnly`, text `filter`, VCL implicit URL).
     - `CodeSystem/$subsumes` (THO `v3-ActCode`, SNOMED CT).
     - `ConceptMap/$translate` (`ConceptMap/101`, including consistent error/success encoding parity across R3/R4/R5/R6).
     - `GET /{CodeSystem,ValueSet}?url=...` vs `POST /{CodeSystem,ValueSet}/_search` (form-urlencoded) in both JSON and XML.
3. **ValueSet Compose Set Algebra (`algebra`, 45 5-way suites across R3/R4/R5/R6)**:
   - Verifies exact set equality for `expand(A ∪ B)`, `expand(A \ B)`, `expand(A ∩ B)` (with truncation guards) plus `validate(A ∩ B, x) == validate(A, x) ∧ validate(B, x)` across probe codes from `A \ B`, `A ∩ B`, `B \ A`, and outside:
     - Explicit concept includes/excludes + multi-`valueSet` intersection.
     - Property `=` and `code regex` filters (multi-filter `include` intersection).
     - Multi-parent diamond DAG `is-a` filters (`LEFT` vs `RIGHT`, verifying `DIAMOND`, `SUB_D`, `LEAF_D`).
     - Multi-system `valueSet` ref composition (flat + hierarchical CodeSystems).
     - VCL set algebra (`;`, `-`, `,`) on both diamond DAG (`tx-resource`) and core `administrative-gender`.
     - Real THO `v3-ActCode` (`is-a _ActEncounterCode` vs `code in ...`).
     - Live-discovered bounded SNOMED CT ECL pairs (`OR` / `MINUS` / `AND` AND FHIR compose-level union/exclude/intersection wrapping those ECL ValueSets).
     - R6 nested `filter.filter` (`property: "parent", op: "in", filter: [...]`) on the diamond DAG.
4. **`$closure` Batching-Order Invariance (`closure_order`, 16 4-schedule suites across R3/R4/R5/R6)**:
   - For each concept set (THO `v3-ActCode`, THO `v3-RoleCode`, SNOMED CT multi-level hierarchy with duplicate submission, and multi-system SNOMED + THO + core), executes 4 independent closure tables: one-by-one, single-batch, seeded shuffled variable-sized batches, and reverse one-by-one.
   - Verifies exact equality of normalized closure edge sets across all 4 `version=0` resyncs AND exact equality between incremental delta unions and `version=0` resyncs.

### Triage of the 20 Metamorphic Failures (0 Rust-Only, 100% Shared Upstream)

- **Case**: `pg-{r3,r4,r5,r6}-inline-text-filter-{k1,k2,k3,offset_total,offset_total_plus5}` (20 checks: 5 per release).
- **Symptom**: Unpaged `$expand` with text `filter` returns `expansion.total = 6`, while paged `$expand` with the same `filter` and `count > 0` omits `expansion.total`.
- **Classification**: **Shared Rust + JS upstream design** (`15/15` R3/R4/R5 live-verified `[SHARED-RUST+JS]` against `task204/js`; R6 is identical on Rust and not mounted by JS `1add6c51`). In upstream `tx/workers/expand.js:1548-1552` (comment `A9`), when a text filter is active and `this.count > 0`, FHIRsmith intentionally calls `this.noTotal()` so the server can stop scanning matches as soon as the requested page is full.

---

## Part 2 — HL7 FHIR Schema / StructureDefinition Output Validation

Reproducible script: [`tools/schema_validate_outputs.py`](../../tools/schema_validate_outputs.py).

Command:
```bash
python3 tools/schema_validate_outputs.py \
  --rust-url http://127.0.0.1:19611 \
  --js-url http://127.0.0.1:19612 \
  --releases r3,r4,r5
```

### Summary by Server / Release / Format

| Server | Release | Format | Total Files | Clean (0 errors) | With Errors | Total Errors | Warnings |
|---|---|---|---:|---:|---:|---:|---:|
| rust | r3 | json | 42 | 35 | 7 | 33 | 76 |
| rust | r3 | xml | 42 | 35 | 7 | 35 | 76 |
| rust | r4 | json | 42 | 36 | 6 | 17 | 113 |
| rust | r4 | xml | 42 | 36 | 6 | 19 | 113 |
| rust | r5 | json | 42 | 37 | 5 | 17 | 71 |
| rust | r5 | xml | 42 | 37 | 5 | 19 | 71 |
| **rust total** | **r3–r5** | **json+xml** | **252** | **216** | **36** | **140** | **520** |
| js | r3 | json | 37 | 31 | 6 | 35 | 41 |
| js | r3 | xml | 37 | 31 | 6 | 35 | 41 |
| js | r4 | json | 37 | 32 | 5 | 22 | 78 |
| js | r4 | xml | 37 | 32 | 5 | 22 | 78 |
| js | r5 | json | 37 | 32 | 5 | 25 | 58 |
| js | r5 | xml | 37 | 32 | 5 | 25 | 58 |
| **js total** | **r3–r5** | **json+xml** | **222** | **190** | **32** | **164** | **354** |

*(Rust validates 5 additional edition-backed probe cases per release×format — SNOMED `$lookup`/`$subsumes`/`$expand` ECL and LOINC `$lookup`/`$expand` — all 30 of which pass with **0 errors** in both JSON and XML.)*

### Summary by Resource Category (Rust, R3/R4/R5 JSON + XML)

| Category | Total Files | Clean (0 errors) | With Errors | Total Errors | Classification |
|---|---:|---:|---:|---:|---|
| `CodeSystem/read` | 6 | 6 | 0 | 0 | 100% clean |
| `ValueSet/read` | 6 | 6 | 0 | 0 | 100% clean |
| `ConceptMap/$closure` | 6 | 6 | 0 | 0 | 100% clean |
| `OperationOutcome/error` | 36 | 36 | 0 | 0 | 100% clean |
| `Parameters/$batch-validate-code` | 12 | 12 | 0 | 0 | 100% clean |
| `Parameters/$lookup` | 36 | 36 | 0 | 0 | 100% clean |
| `Parameters/$subsumes` | 12 | 12 | 0 | 0 | 100% clean |
| `Parameters/$translate` | 12 | 12 | 0 | 0 | 100% clean |
| `Parameters/$validate-code` | 30 | 30 | 0 | 0 | 100% clean |
| `ValueSet/$expand` | 54 | 40 | 14 | 24 | 100% shared Rust+JS (Findings S3, S4) |
| `Bundle/search` | 30 | 20 | 10 | 60 | 100% shared Rust+JS (Finding S5) |
| `TerminologyCapabilities` | 6 | 0 | 6 | 20 | 100% shared Rust+JS (Findings S1, S2) |
| `CapabilityStatement` | 6 | 0 | 6 | 36 | Shared Rust+JS (Finding S6); JS has extra R3 bug |
| **Total** | **252** | **216** | **36** | **140** | **0 Rust-only schema errors** |

### Exhaustive Classification of All Schema Validation Errors

Every `severity=error` reported by `validator_cli.jar` 7.0.6 was inspected and cross-checked against live JS `task204/js` (`1add6c51`):

1. **S1 — R3 `TerminologyCapabilities` (`Parameters` `inv-1` error, SHARED Rust+JS)**:
   - Files: `r3/tc-metadata.{json,xml}` (8 errors per file on both Rust and JS).
   - Error: `Constraint failed: inv-1: 'A parameter must have only one of (value, resource, part)'` on `{"name": "version"}` entries for CodeSystems without a version.
   - Cause: Upstream `tx/xversion/xv-terminologyCapabilities.js:206-215` intentionally pushes bare `{ name: 'version' }` with no value; Rust `src/release.rs:1861-1869` mirrors this for byte/canonical parity.
2. **S2 — R4/R5 `TerminologyCapabilities` (`tcp-3` invariant error, SHARED Rust+JS)**:
   - Files: `{r4,r5}/tc-metadata.{json,xml}` (1 error per file on both Rust and JS).
   - Error: `Constraint failed: tcp-3: 'If kind = instance, implementation must be present and software may be present'`.
   - Cause: Upstream `tx/workers/metadata.js:319-344` sets `kind: 'instance'` without an `implementation` block; Rust `src/http/resources.rs:160-172` mirrors this for parity.
3. **S3 — `ValueSet/$expand` without `includeDefinition=true` on `shareablevalueset`-profiled ValueSets (SHARED Rust+JS)**:
   - Files: `{r3,r4,r5}/{expand-gender,expand-obs-filter}.{json,xml}` (12 files; identical errors on both Rust and JS).
   - Error: `ValueSet.description: minimum required = 1` (and `ValueSet.publisher` on R3/R4) from `http://hl7.org/fhir/StructureDefinition/shareablevalueset`.
   - Cause: Both JS (`tx/workers/expand.js` `expandSeen`) and Rust (`src/engine/expand.rs` `returned_elements`) retain `meta.profile` while omitting `description`/`publisher` when `includeDefinition` is false. With `includeDefinition=true` (`expand-gender-with-def.{json,xml}`), **6/6 files pass with 0 errors** on both Rust and JS.
4. **S4 — R3 `ValueSet/$expand` on `ucum-common` emits `expansion-issue` extension (SHARED Rust+JS)**:
   - Files: `r3/expand-ucum-paged.{json,xml}` (2 errors per file on both Rust and JS).
   - Error: `The extension http://hl7.org/fhir/StructureDefinition/expansion-issue could not be found so is not allowed here`.
   - Cause: STU3's `ValueSet-ucum-common.json` includes 6 codes invalid under UCUM 2.2 (`[M'U]`, `[ppt]`, `{Ehrlich'U}/100g`, `{G}U`, `iU`, `mmol/kg[H20]`). Both JS (`tx/workers/expand.js:751`) and Rust (`src/engine/expand.rs:369`) attach the `expansion-issue` extension referencing contained `#oo1` (`VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE`), which is not defined in the STU3 core package. R4 and R5 `expand-ucum-paged` pass with **0 errors**.
5. **S5 — `Bundle/search` with `_elements` subsetting (SHARED Rust+JS)**:
   - Files: `{r3,r4,r5}/search-cs-paged.{json,xml}` (`_elements=url,version,name,status`, 6 files) and `{r3,r4}/search-cs-paged-with-content.{json,xml}` (`_elements=url,version,name,status,content`, 4 files).
   - Error: `CodeSystem.content: minimum required = 1` (plus R5 `csd-4`) when `content` is not in `_elements`; and when `content` is included, loaded supplement CodeSystems fail because `supplements` is omitted by `_elements` (R4) or stripped by STU3 conversion (`xv-codesystem.js:201-203` / `release.rs:1060-1065`) while `content="supplement"` is not in STU3 `CodeSystemContentMode` (R3).
   - Cause: Both JS (`tx/workers/search.js:471-492`) and Rust (`src/http/search.rs`) emit only `resourceType`, `id`, requested `_elements`, and `meta.tag = SUBSETTED` without auto-injecting mandatory elements. Full searches (`search-cs-by-url`, `search-vs-by-url`, `search-vs-post-form`) and R5 `search-cs-paged-with-content` pass with **0 errors** (20/30 Bundle files clean).
6. **S6 — `CapabilityStatement` `application-feature` extension & JS-only R3 `acceptUnknown` bug (SHARED Rust+JS + JS-only defect)**:
   - Files: `{r3,r4,r5}/cap-metadata.{json,xml}` (6 Rust files, 6 JS files).
   - Error: `validator_cli.jar` 7.0.6 resolves `http://hl7.org/fhir/uv/application-feature/StructureDefinition/feature` against its older bundled `1.0.0-ballot` definition (which sliced `code` on `CapabilityStatement.rest`), whereas HL7 `tx-tests` / `tx-ecosystem` requires the newer `definition` + `value` form on `CapabilityStatement.extension` emitted by both Rust and JS. (The 2-error difference between Rust JSON and Rust XML on `cap-metadata` is a validator 7.0.6 lazy-loading quirk where JSON emits a single "extension could not be found" on `extension[0]` before resolving `1.0.0-ballot` on `extension[1]`, whereas XML resolves `1.0.0-ballot` on both; JS emits 7 errors on both JSON and XML because of its extra `qualifier` sub-extension.)
   - **JS-only schema error**: On STU3 (`js/r3/cap-metadata.{json,xml}`), JS omits mandatory `CapabilityStatement.acceptUnknown` (`minimum required = 1, but only found 0`). **Rust properly emits `acceptUnknown` on `/r3` and passes this check cleanly.**

---

## Verification

All checks run under `/home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with shared `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task259/target-shared` and `RUSTFLAGS="-C debuginfo=0" CARGO_INCREMENTAL=0`:

- `cargo fmt --check` — PASS
- `cargo clippy --workspace --all-targets -- -D warnings` — PASS (0 warnings)
- `cargo test -p tx-fuzz` — PASS (including all 10 `metamorphic::tests::*` unit tests covering all 9 invariants)
- Temporary live server scratch (`/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task259/meta-live/`) pruned after capturing final metrics.
