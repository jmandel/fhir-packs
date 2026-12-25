# Task 265: Post-Refactor 3-Way `tx-fuzz` Campaign & `upstream_bugs.rs` Audit

Measured on **2026-12-08** immediately after Tasks 262–264 (Wave 1 Tier-1 fixes + Wave 2 structural refactor) landed on `main` @ `97de7f76`, comparing three live terminology servers side-by-side on matched editions across **FHIR STU3 (`/r3`), R4 (`/r4`), R5 (`/r5`)** (plus `/r6` in metamorphic checks):

1. **Oracle**: Classic JS `HealthIntersections/FHIRsmith` `origin/main` @ **`280b0906`** (includes merged PR `#492` `fix/fuzz-bugs-2026-12` — 23 upstream bug-fix commits!)
2. **Candidate 1**: PR `#489` `sqlite-v2` JS `fork/sqlite-v2-format-round2` @ **`e8c35bc9`** (rebased onto `280b0906`, includes cleanup & runtime fixes `5886a24d..e8c35bc9`, reading Round-4 `editions-r4dev-final/*.db` via `sqlite-v2:`)
3. **Candidate 2**: Rust `fhirsmith-next` release binary **`server-t264b`** (`main` @ `97de7f76`, reading identical Round-4 `editions-r4dev-final/*.db` with `fhirsmith_expansion_order: true`)

---

## Executive Summary

- **Total differential, metamorphic, stress & targeted probe volume**: **18,843 live test cases / checks** (**~40,000+ live HTTP requests** across all 3 servers):
  - **Full 3-Way Sweep** (`aligned16`, R3/R4/R5, all 51 stateless families + 4 stateful suites + `concurrency_deep`, `scale=2`, `seed=20261208`): **10,766 cases** (9,926 3-way stateless + 840 stateful/concurrency), `failed_tasks=0`, `dropped_tasks=0`, `oracle_transport_error=0`.
  - **Dedicated `supx` 3-Way Sweep** (`aligned16` + `loinc-supplement-uz.json`, R3/R4/R5, `scale=2`, `seed=20261209`): **598 cases** (`rust_500=0`, `failed_tasks=0`).
  - **Wave 1 + PR `#489` Targeted 3-Way Probes**: **19 targeted probes** exercising 30-level diamond DAG, `used-supplement` (`offset >= total`), `rank_when_batch` (`$expand?property=*`), `%01url` search sentinel, XML duplicate choice, PR `#489` `SnomedV2Provider._extendLookup` (`e8c35bc9`), cooperative leading-zero SNOMED filters (`0701dfea`), and ICD-11 MMS hierarchical `$expand` parent prefetch.
  - **Metamorphic Property Suite** (all 9 invariants across R3/R4/R5/R6, `scale=2`, `seed=20261208`, cross-checked against Classic JS `280b0906`): **4,012 checks** — **0 Rust-only violations**.
  - **Concurrency & Pathological Stress Suite** (`16` workers × `2` rounds × 4 phases, `full` profile, R3/R4/R5, Rust vs Classic JS `280b0906`): **3,448 Rust + 3,452 JS requests** — **PASS** (`0` 5xx, `0` timeouts, `0` determinism mismatches, `0` cache-bleed, `0` non-metadata diffs).
- **Verdict — Rust `server-t264b`**: **0 regressions** from Task 262 + Task 264 Wave 1 & Wave 2 refactors. Every divergence against Classic JS `280b0906` is accounted for as either (a) one of the 23 upstream fixes that just landed in merged PR `#492` (`280b0906`) where `server-t264b` still mirrors pre-PR-`#492` `456744bf` behavior, (b) previously documented open upstream JS bugs (`t260-venv-3way.md`, `t261-supx-3way.md`), or (c) known V2-vs-Classic edition/provider differences where Rust matches PR `#489` `e8c35bc9` identically.
- **Verdict — PR `#489` `e8c35bc9`**: **0 new regressions** from cleanup commits `5886a24d..e8c35bc9` (**98.70%** accepted parity / **98.02%** strict exact across 9,926 stateless cases vs Classic JS `280b0906`; `lookup` 100.0% valid parity; `supx` 95.99% accepted parity with `0` status/order diffs). One upstream PR `#492` sync gap was spotted on OMOP whole-system `$expand` (`ed-r4-00048`/`ed-r5-00038`: Classic `cs-omop.js` now returns typed `422 CODESYSTEM_TOO_LARGE_TO_ITERATE` via `a2fcfb4b`, while `sqlite-v2` OMOP still emits `500` from `meta.compatibility.wholeSystemRefusalMessage`).
- **Tooling enhancement (`crates/tx-fuzz`)**: Added `--port-base` flag to `tx-fuzz stress` (`crates/tx-fuzz/src/{main.rs,stress.rs}`) so stress runs bind strictly inside deterministic port ranges.

---

## 1. Full 3-Way Sweep & Dedicated `supx` Results

### Headline Matrix

| Run & Pair | Total | Valid Oracle | Strict Exact (`BYTE+CANON`) | Accepted Parity | Order | Semantic | Status | LHS 500 (unmatched) | `UPSTREAM_JS_BUG` | `ORACLE_OFFLINE` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **Full 3-Way (`seed=20261208`) — Rust vs Classic `280b0906`** | 10,766 | 10,658 | 10,098 (94.75%) | 10,240 (96.08%) | 22 | 287 | 105 | 4* | 75 | 33 |
| **Full 3-Way (`seed=20261208`) — PR `#489` `e8c35bc9` vs Classic `280b0906`** | 9,926 | 9,925 | 9,728 (98.02%) | 9,796 (98.70%) | 20 | 89 | 18 | 2* | 1 | 0 |
| **Full 3-Way (`seed=20261208`) — Rust vs PR `#489` `e8c35bc9`** | 9,926 | 9,821 | 9,391 (95.62%) | 9,511 (96.84%) | 2 | 217 | 89 | 2* | 72 | 33 |
| **Dedicated `supx` (`seed=20261209`, `+loinc-supp-uz`) — Rust vs Classic** | 598 | 592 | 475 (80.24%) | 475 (80.24%) | 2 | 55 | 60 | 0 | 6 | 0 |
| **Dedicated `supx` (`seed=20261209`, `+loinc-supp-uz`) — PR `#489` vs Classic** | 598 | 598 | 568 (94.98%) | 574 (95.99%) | 0 | 24 | 0 | 0 | 0 | 0 |
| **Dedicated `supx` (`seed=20261209`, `+loinc-supp-uz`) — Rust vs PR `#489`** | 598 | 592 | 499 (84.29%) | 499 (84.29%) | 2 | 31 | 60 | 0 | 6 | 0 |

*\*All 4 Rust HTTP 500s (`rest-r4-00018`, `rest-r5-00064`, `ed-r4-00048`, `ed-r5-00038`) and both PR `#489` V2 HTTP 500s (`ed-r4-00048`, `ed-r5-00038`) are deliberate pre-PR-`#492` compatibility mirrors (`9b9a3f94` & `a2fcfb4b` — see Section 2).*

### Stateful & Concurrency Families (`full-3way`, 840 steps, Rust vs Classic `280b0906`)

| Family | Steps | Exact | Accepted Non-Semantic | Unexplained |
|---|---:|---:|---:|---:|
| `stateful_cache` | 130 | 122 | 8 (`cache_closed_prose`) | **0** |
| `stateful_closure` | 152 | 152 | 0 | **0** |
| `closure_and_session_deep` (`stateful_deep` + `closure_and_session_deep`) | 226 | 224 | 2 (`cache_closed_prose`) | **0** |
| `session_closure_xrel_deep` | 210 | 198 | 12 (`cache_closed_prose`) | **0** |
| `concurrency_deep` | 122 | 118 | 2 (`cache_closed_prose`) | 2 (`malformed_json` PR `#492` `a85027db` OO `diagnostics` field) |

---

## 2. Root-Cause Triage of Every Divergence Cluster

### (a) Rust `server-t264b` vs Classic JS `280b0906` (`418` unexplained in `full-3way`) — **0 Refactor Regressions**

| Category | Count | Root Cause & Verification |
|---|---:|---|
| **1. Upstream PR `#492` (`280b0906`) fixes now live in JS** | **165** | Classic JS `280b0906` merged 23 fixes from PR `#492` (`fix/fuzz-bugs-2026-12`), while `server-t264b` (and existing Rust regression tests `tests/editions/omop_unii.rs`, `tests/regressions/answers_task249_upstream4567.rs`) still mirrors pre-PR-`#492` `456744bf`:<br>• `a85027db` malformed JSON 400 JSON OO without `diagnostics` (**66**; replaces `UPSTREAM-BUG-070`)<br>• `f0d1494f` `used-supplement` retained on empty/filtered expansions (**22**; replaces `054`)<br>• `f880fd15` multi-`value[x]` / mixed choice 400 `TX_PARAM_MULTIPLE_VALUES` (**12**; replaces `049`)<br>• `3c62c2e5` sessionless `additionalResources` cycle detection 400 `VALUESET_CIRCULAR_REFERENCE` (**11**)<br>• `4505b793` int32 bounds 400 `TX_PARAM_WRONG_TYPE` (**8**; replaces `081`)<br>• `f1655243` `lockedDate` 422 without `diagnostics` (**8**)<br>• `9b9a3f94` `POST /_search` numeric JSON (`rest-r4-00018`/`rest-r5-00064` 500→200, `rest-r4-00058`/`rest-r5-00044` `_count`, `advp-r4-00081`/`xmlw-r5-00056` 400) & non-comma repeated query links `advp-r4-00086`/`rest-r4-00014` (**9**; replaces `046`)<br>• `f32d4bc8` `$batch-validate-code` 405 wording & XML nested params (**7**; replaces `083`)<br>• `91019b30` lookup omits empty description on displayless parent/child (**5**; replaces `053b`)<br>• `21ff4f10` R5 `$translate` strips R4 `equivalence` (**5**; replaces `075`)<br>• `a2fcfb4b` OMOP whole-system 422 `CODESYSTEM_TOO_LARGE_TO_ITERATE` vs legacy 500 (**2**: `ed-r4-00048`/`ed-r5-00038`)<br>• `a8d5dc28` deduplicate `preferredForLanguage` (**2**; replaces `066`)<br>• `cc5fb8ef` VCL astral surrogate preservation (**1**: `vcl-r5-00052`; replaces `051`) |
| **2. Pre-existing documented upstream JS bugs (`t260`, `t261`)** | **103** | • `supplement_complex_deep` (**93** in `full-3way`, matching `117` in `supx-3way` with `loinc-supp-uz`): exact 5 upstream JS bugs catalogued in `docs/review/t261-supx-3way.md` (outer grouping VS `422 VALUESET_SUPPLEMENT_MISSING`, `valueset-expansion-parameter` / imported child `useSupplement` ignored in `$validate-code`, `coding` `$lookup` omits `txp.supplements`).<br>• `validator_envelope_deep` (**10**): exact `check-codings.js:69` `|version` bug documented in `docs/review/t260-venv-3way.md`. |
| **3. V2-vs-Classic edition/provider differences (Rust == PR `#489` EXACT)** | **108** | Rust and PR `#489` `e8c35bc9` agree identically on Round-4 `.db` editions, differing from Classic JS `.cache`/classic SQLite providers (SNOMED ECL dot-refinement/history/member-field order & unsupported ASTs, NDC expansion property order, LOINC `copyright` filter, UNII `count=0`, SNOMED implicit ConceptMap `equal` vs `equivalent`, `supx` supplement displays). |
| **4. Pre-existing non-refactor minor/tooling diffs** | **42** | • `diagnostics=true` timing trace on 422 errors (**20**)<br>• `/metadata` server-identity `date`/`acceptUnknown` outside `xml_wire_deep` (**16**)<br>• `multiedition_ecl_version_deep` batch/CC/check-system-version (**15**, of which 9 overlap category 1/3)<br>• ECL `effectiveTime != ""` accepted by Rust, rejected 400 by JS (**3**: `advg-r4-00007`, `v5pse-r4-00080`)<br>• SCG overrun wording `[n/a: overrun]` (**3**: `vcs-r4-00017`, `advg-r4-00035`) & HTML Accept header (**2**: `v2mut-r4-00047`). |
| **Genuine Task 262–264 Rust Refactor Regressions** | **0** | **Verified zero across all 56 families and 10,766 requests.** |

### (b) PR `#489` `e8c35bc9` vs Classic JS `280b0906` (`129` unexplained in `full-3way`) — **0 Cleanup Regressions**

All 129 unexplained diffs out of 9,925 valid cases (**98.70% accepted parity**, **98.02% strict exact**, **9,648 byte-exact**, **0 coverage alerts**) are pre-existing V2-vs-Classic differences — **zero** regressions from PR `#489` cleanup commits `5886a24d..e8c35bc9`:
- **22** SNOMED ECL dot-refinement / history-with-`C` / refset ordering differences (`multiedition_ecl_version_deep`, `adversarial_grammars`, `editions_advanced_deep`, `procedural_search_and_ecl_deep`).
- **23** `supplement_complex_deep` (V2 correctly applies supplements in SNOMED ECL / RxNorm text filters; classic ICD-11 post-coord supplement lookup wording).
- **20** `ORDER_ONLY_DIFF` (12 NDC expansion property order, 6 LOINC `AnswerList` lookup param order, 2 SNOMED ECL contains order).
- **16** SNOMED ECL unsupported AST / member-field status diffs (`13` `400 vs 200` + `3` `200 vs 400`).
- **9** `diagnostics` ms-trace diffs (`0ms` vs `1ms` in `$.issue[0].diagnostics`), **8** SNOMED implicit ConceptMap `equal` vs `equivalent`, **4** `pdeep-r4-00394` (`sct-deep-flt`), **3** LOINC `copyright`, **2** UNII `count=0` (`200 vs 422`), **2** `pdeep-r4-00392`, **2** HTML Accept (`v2mut-r4-00047`), **1** `pdeep-r5-00435`, **1** `advg-r5-00037`, **1** `ecl-r4-00044`, **13** misc singletons.
- **1 actionable PR `#492` sync note for PR `#489` (`2` cases)**: `ed-r4-00048` & `ed-r5-00038` (`omop-whole`) return HTTP `500` on `sqlite-v2` (from `meta.compatibility.wholeSystemRefusalMessage`) while Classic `cs-omop.js` was upgraded by PR `#492` (`a2fcfb4b`) to return typed `422 too-costly` (`CODESYSTEM_TOO_LARGE_TO_ITERATE`).

---

## 3. Targeted Wave 1 & PR `#489` 3-Way Probes (`19` probes)

| Probe | Target Fix | Rust `t264b` | Classic `280b0906` | PR `#489` `e8c35bc9` | Verdict |
|---|---|---:|---:|---:|---|
| `diamond_6_hit` / `diamond_6_miss` | Compose DAG correctness | 200 (`1.1–10.7 ms`) | 200 (`14.3–25.1 ms`) | 200 (`13.9–19.5 ms`) | **3-way EXACT** |
| `diamond_30_hit` / `diamond_30_miss` | Wave 1 memoized compose DAG ($2^{30}$ paths) | **200 (`1.5–2.7 ms`)** | **TIMEOUT (>8,000 ms)** | **TIMEOUT (>8,000 ms)** | **Rust $O(N)$ vs JS exponential hang** |
| `used_supplement_offset_past_end` | `used-supplement` retained on `offset >= total` | 200 (`1.4 ms`) | *(blocked by prior diamond30)* | 200 | **Rust == V2 EXACT** (`used-supplement` present) |
| `expand_property_star_snomed` / `loinc` | Wave 1 `rank_when_batch` (`property=*`) | 200 (`34.2 / 66.8 ms`) | 200 (`43.4 / 183.5 ms`) | 200 (`1456.6 / 23.0 ms`) | **3-way EXACT** (after `date` mask) |
| `search_sentinel_01url_vs` / `_cs` / `normal` | Wave 1 `%01url` search sentinel | 200 (`0.6–6.9 ms`) | 200 (`3.9–10.5 ms`) | 200 (`3.2–7.8 ms`) | **3-way EXACT** (`total=0` on `%01`, `total=1` on normal) |
| `xml_duplicate_choice_param` | Wave 1 XML duplicate `value[x]` rejection | 400 (`0.7 ms`) | 400 (`7.8 ms`) | 400 (`7.9 ms`) | **All 3 reject HTTP 400 `invalid`** |
| `pr489_sct_lookup_extend_txparams` / `normalform` | PR `#489` `e8c35bc9` `_extendLookup` `txParams` | 200 (`5.0–5.1 ms`) | 200 (`5.1–293.2 ms`) | 200 (`7.6–16.9 ms`) | **3-way EXACT** |
| `pr489_sct_leading_zero_filter_{00,01,05,007,010}` | PR `#489` `0701dfea` cooperative leading-zero filter | 200 (`5.8–206 ms`) | 200 (`24.9–1266 ms`) | 200 (`26.6–955 ms`) | **All 3 HTTP 200** (parity verified) |
| `pr489_icd11_hier_expand_prefetch` | PR `#489` `_loadParents` hierarchical `$expand` | **200 (`4.9 ms`)** | 200 (`152.6 ms`) | **200 (`15.4 ms`)** | **3-way EXACT** (PR `#489` **9.9×** faster than Classic; Rust **31.1×** faster) |

---

## 4. Metamorphic (`4,012` checks) & Stress (`6,900` requests) Verification

### Metamorphic Property Suite (`r3,r4,r5,r6`, `scale=2`, `seed=20261208`, cross-checked vs Classic JS `280b0906`)

| Invariant | Total | Passed | Failed | Rust-Only | Shared Rust+JS | Notes |
|---|---:|---:|---:|---:|---:|---|
| 1. Paging Stitch (`paging`) | 842 | 822 | 20 | **0** | 15 | All 20 = known FHIRsmith `inline_text_filter` omits `total` when paged (15 R3/R4/R5 confirmed shared + 5 identical R6) |
| 2. `$expand` ↔ `$validate-code` (`roundtrip`) | 1,607 | 1,607 | 0 | **0** | 0 | 100.0% |
| 3. `$subsumes` Algebraic Laws (`subsumes`) | 1,034 | 1,034 | 0 | **0** | 0 | 100.0% |
| 4. JSON ↔ XML Equivalence (`xml`) | 204 | 200 | 4 | **0** | 0 | 100% on R3/R4/R5; 4 R6 unchecked (`r6_resources` not loaded → empty `entry: []`) |
| 5. Determinism & Isolation (`determinism`) | 160 | 160 | 0 | **0** | 0 | 100.0% |
| 6. Batch vs Single (`batch`) | 20 | 20 | 0 | **0** | 0 | 100.0% |
| 7. Encoding Equivalence (`encoding`) | 100 | 98 | 2 | **0** | 0 | 100% on R3/R4/R5; 2 R6 unchecked (same empty-catalog `entry: []`) |
| 8. Compose Set Algebra (`algebra`) | 45 | 43 | 2 | **0** | 0 | 100% on R3/R4/R5; 2 R6 unchecked (no R6 THO loaded) |
| **Total** | **4,012** | **3,984** | **28** | **0** | **15** | **0 Rust-only invariant violations** |

### Stress Suite (`workers=16`, `rounds=2`, `profile=full`, `r3,r4,r5`, `seed=20261208`) — **PASS**

- **Requests**: `3,448` Rust + `3,452` Classic JS across all 4 phases (`phase1_closure_storm`, `phase2_determinism_mix`, `phase3_tx_resource_churn`, `phase4_pathological_watchdog`).
- **Errors**: `0` Rust 5xx, `0` JS 5xx, `0` timeouts, `0` transport errors, `0` schema/health errors, `0` determinism mismatches, `0` cache-bleed errors, `0` non-metadata baseline diffs (all 4 baseline diffs are `/metadata` server identity).
- **Latency & Memory**: Rust p50/p95/p99/max **`0.6 / 3.2 / 14.4 / 108.3 ms`** (peak `VmRSS` **`782.0 MiB`**, 1 proc serving R3+R4+R5) vs Classic JS **`6.3 / 55.4 / 151.0 / 580.4 ms`** (peak `VmRSS` **`1,327.4 MiB`** max single proc).

---

## 5. Audit of `crates/tx-fuzz/src/comparator/upstream_bugs.rs` Against `280b0906`

Out of **35** declared `UPSTREAM_JS_BUG` rules (plus dynamic `js_500_crash`):

- **Still firing against Classic JS `280b0906` (8 named rules = `62` hits + `13` `js_500_crash` = `75` total)**:
  - `UPSTREAM_JS_BUG:085_app_xml_body_unparsed`: **29** hits
  - `UPSTREAM_JS_BUG:js_json_lone_surrogate_accepted`: **12** hits
  - `UPSTREAM_JS_BUG:045_vcl_and_code_filter_union`: **6** hits
  - `UPSTREAM_JS_BUG:087_stu3_translate_product_code_dropped`: **6** hits
  - `UPSTREAM_JS_BUG:086_accept_q_factor_inversion`: **4** hits
  - `UPSTREAM_JS_BUG:067_scg_concrete_ecl_dropped`: **2** hits
  - `UPSTREAM_JS_BUG:084_post_search_xml_parameters`: **2** hits
  - `UPSTREAM_JS_BUG:055_matchesForDisplay_reversed_lang`: **1** hit
  - Dynamic `UPSTREAM_JS_BUG:js_500_crash`: **13** hits (`rust=400`: 6 in `supx`, `rust=422`: 6 in `i18np`, `rust=200`: 1 in `advg`)
- **Dropped to `0` hits because merged PR `#492` (`280b0906`) fixed them upstream (23 rule IDs)** — plus `052` fixed earlier in `#486` (`cf552800`):
  - `046` (`9b9a3f94`), `049` (`f880fd15`), `051` (`cc5fb8ef`), `053a` (`787f9743`), `053b` (`91019b30`), `053c` (`d51bc71a`), `054` (`f0d1494f`), `056` (`c48afb0a`), `058` (`bcf3e562`), `065` (`9c07f70b`), `066` (`a8d5dc28`), `068` (`cc5fb8ef`), `070` (`a85027db`), `071`/`072`/`078`/`082` (`89cd79f3`), `075` (`21ff4f10`), `076` (`787f9743`), `077` (`7fe384bd`), `080` (`fe59b876`), `081` × 2 (`4505b793`), `083` (`f32d4bc8`).
- **`0` hits in this seed/profile (unfixed / conditional)**: `069_expand_ignores_vcl_of_op_extension`, `073_classic_scg_gb_vs_us_preferred_display`.
- **Retention decision**: All PR `#492` rules are **retained** in `upstream_bugs.rs` without deletion because `crates/tx-fuzz/src/server_pair.rs:187` still defaults `--js-root` to `.agent-scratch/fhirsmith-next/runs/tx-fuzz/js-upstream-main` (pinned at pre-PR-`#492` commit `456744bf`) and `crates/tx-fuzz/src/comparator/tests.rs` unit-tests them. Because every matcher verifies the exact broken JS response shape, keeping them has **0 false-positive impact** when running against `280b0906` while maintaining full backward compatibility with `456744bf`. Once `runs/tx-fuzz/js-upstream-main` is advanced to `280b0906` and Rust aligns with the PR `#492` error/search/OMOP contracts above, those 23 rules can be retired cleanly in a single follow-up PR.
