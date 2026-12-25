# Task 268 Stage 2 (Track 1B): Live Full HL7 IG Publisher Dual-Run Report — Wave B (7 More Diverse IGs; 25 Cumulative)

## Executive Summary

We executed **16 full live HL7 IG Publisher (`publisher.jar` v3.0.9) builds** (14 initial dual builds + 2 post-fix live re-verification dual builds) across **7 new diverse real-world HL7 Implementation Guides** (strictly disjoint from the 18 IGs previously built in Tasks 261, 266, and 268 Wave A: `fhir-ipa`, `fhir-ips`, `davinci-ecdx`, `fhir-mCODE-ig`, `dk-core`, `ch-elm`, `au-fhir-core`, `eu-laboratory`, `fhir-omop-ig`, `eu-mpd-r5`, `eu-base-r5`, `ch-core`, `au-fhir-base`, `ch-vacd`, `ch-emed`, `fhir-sdc`, `fhir-bfdr`, `eu-hdr`), pushing the cumulative live `publisher.jar` parity matrix to **25 distinct HL7 IGs**. Both JS terminology server baselines and both FHIR releases (**R4** and **R5**) were exercised end-to-end:

- **Group A — National SNOMED CT / Multilingual / EU (4 IGs: 3 R4 + 1 R5, All 34 Editions)**:
  - **Oracle**: PR `#489` `sqlite-v2` JS (`fork/sqlite-v2-format-round2` @ `2d7451db`) with all **34** non-empty `editions-r4dev-final/*.db` editions (Australian `sct-au-20230731`, Swiss `sct-ch-20260607`/`20230607`, Belgian, Danish, Spanish, Swedish, Dutch, UK, US, IPS, LOINC 2.81–2.83, RxNorm, CPT, NDC, ICD-11, OMOP, UNII).
  - **IGs**: `hl7au/au-fhir-erequesting` (R4, Australian Sparked eRequesting, AU SNOMED), `hl7-eu/eps` (R4, HL7 Europe Patient Summary, multilingual), `ehealthsuisse/ch-epr-fhir` (R4, Swiss Electronic Patient Record FHIR, DE/FR/IT/RM/EN), `hl7-eu/imaging-r5` (**R5**, HL7 Europe Imaging Study Report).
- **Group B — US / UV Clinical Reasoning & Vital Records (3 R4 IGs, Matched 16 Editions)**:
  - **Oracle**: Classic JS `origin/main` @ `1fd53e86` (post-PR `#494` merge, `snomed.load = "mmap"` over v21 `.cache`, classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-`#489` `rxnorm-v2`).
  - **IGs**: `HL7/vrdr` (R4, US Vital Records Death Reporting — ICD-10/LOINC/SNOMED/jurisdictional ValueSets & ConceptMaps), `HL7/cqf-measures` (R4, Quality Measure IG), `HL7/cqf-recommendations` (R4, `hl7.fhir.uv.cpg` / CPG-on-FHIR Clinical Practice Guidelines).
  - *(Candidate substitutions: `hl7-be/lab` depended on `hl7.be.fhir.template#current` absent from local cache; `HL7/fhir-shc-vaccination` failed upstream Jekyll `Liquid Exception: Could not locate the included file 'workflow.svg'`; `HL7/fhir-order-catalog` failed upstream `publisher.jar` R5→RN conversion on `ChargeItemDefinition`; `HL7/US-Core` hit `java.lang.OutOfMemoryError` under the `-Xmx4g` heap cap in `ComparisonRenderer.renderValueSet`; `HL7/carin-bb` exited before generating QA XML (`0` files). All were cleanly substituted with `ehealthsuisse/ch-epr-fhir`, `HL7/cqf-measures`, and `HL7/cqf-recommendations`.)*
- **Candidate**: Rust `fhirsmith-next` — Stage 1 release binary `server-t268-s1` (`task268-stage1` @ `6cd4f56`), then rebuilt & live re-verified after fixing **1 genuine Rust parity bug** on branch `task268-pub-wave-b`.

Each Publisher run executed in an isolated copy of the IG repository with a fresh empty `input-cache/txcache`, `-tx http://127.0.0.1:<proxy>/{r4|r5}`, `-ecosystem n/a`, and `-Dfhir.settings.path=<settings.json>` (`ssrfProtectionEnabled: false`), serialized under `heavy.lock` on ports `19740..19769`. Every build verified **0 terminology leaks to `tx.fhir.org`** via `output/qa-txservers.html`.

### Headline Findings

1. **1 genuine Rust parity bug uncovered on live R5 `hl7-eu/imaging-r5` build, fixed cleanly in `src/edition/paging.rs` with an offline deterministic regression test, and live re-verified**:
   - **Bug P4 (`hl7-eu/imaging-r5` [R5], `ValueSet/ImEUValueSetAllSnomedLoinc|1.0.0-ballot`, 3 `$expand` diffs)**: `ImEUValueSetAllSnomedLoinc` combines two whole-system includes (`http://loinc.org` + `http://snomed.info/sct`), so `provider_selects(n)` is `false` and `direct()` calls `Edition::usual_whole_page()` → `walk_from_roots()` (`src/edition/paging.rs:346`). When `self.catalog().closure.is_some()` (LOINC's explicit `ancestor` closure), `walk_from_roots()` walked raw concept IDs `(1..=self.total)` (`LP100001-9`… LOINC Parts) instead of `ix_order.walk` (`100000-9`… numeric LOINC terms), diverging from both PR `#489` (`tx/sqlite-v2/provider.js:756-758`) and Classic JS (`tx/cs/cs-loinc.js:815`). Because the global Uzbek LOINC supplement (`loinc-supplement-uz|2.82`) covers numeric LOINC terms (`100063-7`…) and not `LP100*` Parts, Rust also omitted `used-supplement: https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz|2.82` on 2 of the 3 calls. Reading `ix_order.walk` (falling back to `ix_order.ids`) in `walk_from_roots()` when `self.catalog().closure.is_some()` restored **100.00% byte-for-byte R5 TX & QA parity on `hl7-eu/imaging-r5`** (`228 / 228` functional TX calls strictly equal, `0` diffs, exact `100000-9..100899-4` code order, exact `used-supplement` parameter).
2. **100.00% QA Parity Across All 7 New Real-World IGs Post-Fix (`1,449 / 1,449` QA XML files equal, `0` issue diffs, `0` `qa.txt` diffs, `0` `qa.json` metric deltas — including `0` suppressed hint/warning deltas)**:
   - **2,078 / 2,078** paired live TX HTTP calls (**0 unmatched**, **0 `tx.fhir.org` leaks**), covering **151 `ValueSet/$expand` calls** (**30,539 expanded codes** across 131 HTTP 200 responses), **12 `$batch-validate-code` calls** (**48 inner validations**), **121 `CodeSystem/$lookup` calls**, **761 `ValueSet/$validate-code` calls**, **750 `CodeSystem/$validate-code` calls**, **12 `CodeSystem/$subsumes` calls**, **237 `ValueSet GET` reads**, **14 `$cache-control` lifecycle calls** (`x-cache-id`/`x-system-cache-id` carried on **1,820** requests, `tx-resource` uploaded on **14** calls), and **20 metadata calls**.
   - **5 of 7 IGs (`au-fhir-ereq`, `eu-imaging-r5` [R5], `fhir-vrdr`, `cqf-measures`, `cqf-recommendations`) achieved 100.00% byte-for-byte TX & QA parity** (`0` functional diffs across `1,260` functional TX calls combined).
   - **2,055 / 2,058 (99.85%)** functional TX calls strictly byte-for-byte equal post-fix; all **3** remaining functional TX diffs are **0 genuine Rust bugs** (`2` cosmetic SNOMED designation tie-break order on `hl7-eu/eps` with verified identical designation multisets, and `1` cosmetic JS `diagnostics` trace field on `422 CODESYSTEM_NOT_ENUMERABLE` on `ehealthsuisse/ch-epr-fhir`).
3. **Performance**: Across all 7 IGs (measured via `publisher.jar` internal `Finished @` elapsed time excluding `heavy.lock` queue waits), Rust completed in **1,067.7s** vs JS **1,085.0s** (**17.3s faster overall**; faster on 4 of 7 IGs: `ch-epr-fhir`, `eu-imaging-r5`, `fhir-vrdr`, `cqf-measures`).
4. **Upstream JS / PR `#489` Regression Check**: **0 new PR `#489` regressions** and **0 new Classic JS `1fd53e86` bugs** were observed across all 7 Wave B IGs.

---

## 1. Per-IG Dual-Run Summary (Post-Fix Live Verified)

| IG Repository (`commit`) | FHIR | Oracle / Editions | Publisher Time (JS / Rust)\* | `qa.json` (Err / Warn / Hint / Suppr-H / Suppr-W) | QA XML Equal (`Issue Diffs`) | TX Calls (JS / Rust) | Paired Equal / Meta / Func Diff | Unmatched | `tx.fhir.org` Leaks |
|---|---|---|---:|---|---|---:|---:|---:|---|
| **`hl7au/au-fhir-erequesting`** (`983c356`) | R4 | PR `#489` `2d7451db` / all-34 | 130.2s / 133.8s | `6 / 166 / 2245 / 39 / 277` (delta `0` all) | **85 / 85 (`0`)** | 116 / 116 | **114 / 2 / 0** | `0 / 0` | `0 / 0` |
| **`hl7-eu/eps`** (`7392dfb`) | R4 | PR `#489` `2d7451db` / all-34 | 140.3s / 144.6s | `1 / 52 / 22 / 475 / 123` (delta `0` all) | **60 / 60 (`0`)** | 653 / 653 | **645 / 6 / 2** | `0 / 0` | `0 / 0` |
| **`ehealthsuisse/ch-epr-fhir`** (`824d4e2`) | R4 | PR `#489` `2d7451db` / all-34 | 209.8s / 207.1s | `21 / 51 / 359 / 64 / 198` (delta `0` all) | **209 / 209 (`0`)** | 155 / 155 | **150 / 4 / 1** | `0 / 0` | `0 / 0` |
| **`hl7-eu/imaging-r5`** (`a49973d`) | **R5** | PR `#489` `2d7451db` / all-34 | 123.3s / 112.9s | `17 / 984 / 18 / 187 / 189` (delta `0` all) | **139 / 139 (`0`)** | 230 / 230 | **228 / 2 / 0** *(was `225/2/3` pre-P4)* | `0 / 0` | `0 / 0` |
| **`HL7/vrdr`** (`6424bbc`) | R4 | Classic `1fd53e86` / matched-16 | 160.4s / 143.1s | `19 / 230 / 200 / 122 / 271` (delta `0` all) | **204 / 204 (`0`)** | 490 / 490 | **488 / 2 / 0** | `0 / 0` | `0 / 0` |
| **`HL7/cqf-measures`** (`9330b08`) | R4 | Classic `1fd53e86` / matched-16 | 94.9s / 91.6s | `189 / 1006 / 100 / 192 / 13` (delta `0` all) | **117 / 117 (`0`)** | 258 / 258 | **256 / 2 / 0** | `0 / 0` | `0 / 0` |
| **`HL7/cqf-recommendations`** (`f5671d6`) | R4 | Classic `1fd53e86` / matched-16 | 226.1s / 234.6s | `1 / 6 / 0 / 534 / 21` (delta `0` all) | **635 / 635 (`0`)** | 176 / 176 | **174 / 2 / 0** | `0 / 0` | `0 / 0` |
| **Total (7 HL7 IGs)** | 6 R4 + 1 R5 | Both Oracles | **1,085.0s / 1,067.7s** | **0 QA metric deltas (all 6 fields)** | **1,449 / 1,449 (`0`)** | **2,078 / 2,078** | **2,055 / 20 / 3** *(0 Rust bugs)* | **`0 / 0`** | **`0 / 0`** |

*\*Internal `publisher.jar` build elapsed time from the `Finished @` log footer (excludes `flock heavy.lock` queue wait; `eu-imaging-r5` timings are from the post-fix live re-verification run; initial pre-P4 `eu-imaging-r5` internal times were `129.1s / 122.9s`).*

---

## 2. TX Traffic Breakdown by Operation (Post-Fix)

| Operation | `au-fhir-ereq` | `eu-eps` | `ch-epr-fhir` | `eu-imaging-r5` | `fhir-vrdr` | `cqf-measures` | `cqf-recommendations` | Total | Post-Fix Functional Diffs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `ValueSet/$validate-code` | 29 | 340 | 84 | 51 | 144 | 46 | 67 | **761** | **0** |
| `CodeSystem/$validate-code` | 39 | 201 | 30 | 135 | 238 | 24 | 83 | **750** | **0** |
| `ValueSet GET` | 39 | 11 | 1 | 6 | 1 | 176 | 3 | **237** | **0** |
| `ValueSet/$expand` | 4 | 24 | 34 | 23 | 56 | 7 | 3 | **151** | 1 *(JS `diagnostics` trace on `422`)* |
| `CodeSystem/$lookup` | 1 | 60 | 0 | 11 | 35 | 1 | 13 | **121** | 2 *(SNOMED desig tie-break order — identical multisets)* |
| `$cache-control` | 2 | 2 | 2 | 2 | 2 | 2 | 2 | **14** | **0** |
| `$batch-validate-code` | 0 | 0 | 0 | 0 | 12 *(48)* | 0 | 0 | **12** *(48 inner)* | **0** |
| `CodeSystem/$subsumes` | 0 | 9 | 0 | 0 | 0 | 0 | 3 | **12** | **0** |
| `GET metadata` | 1 | 3 | 2 | 1 | 1 | 1 | 1 | **10** | *(metadata-only)* |
| `GET metadata?mode=terminology` | 1 | 3 | 2 | 1 | 1 | 1 | 1 | **10** | *(metadata-only)* |
| **Total** | **116** | **653** | **155** | **230** | **490** | **258** | **176** | **2,078** | **3** *(0 Rust bugs)* |

Additional protocol metrics verified end-to-end across all 7 IGs (post-fix):
- **Expanded codes**: **30,539** total codes across **131** HTTP 200 `$expand` responses (`au-fhir-ereq`: 1,815 / 4; `eu-eps`: 10,243 / 24; `ch-epr-fhir`: 2,150 / 33; `eu-imaging-r5`: 7,480 / 20; `fhir-vrdr`: 5,021 / 42; `cqf-measures`: 1,817 / 5; `cqf-recommendations`: 2,013 / 3).
- **TX session cache & uploads**: `POST /{r4|r5}/$cache-control?mode=start` / `mode=finish` paired 100% (`14/14`); `x-cache-id` / `x-system-cache-id` carried on **1,820** requests; `tx-resource` uploaded on **14** requests (`eu-eps`: 2, `ch-epr-fhir`: 4, `eu-imaging-r5`: 1, `fhir-vrdr`: 7).
- **QA text parity**: `qa.txt` showed **0 differing sections and 0 differing lines** across all 7 IGs.

---

## 3. Genuine Rust Parity Bug Uncovered, Fixed & Live Re-Verified

### Bug P4 — `Edition::walk_from_roots()` Walked Raw Concept IDs Instead of `ix_order.walk` for Explicit-Closure Editions (`hl7-eu/imaging-r5`)

- **Impact**: `3` `ValueSet/$expand` TX diffs on R5 `http://hl7.eu/fhir/imaging-r5/ValueSet/ImEUValueSetAllSnomedLoinc|1.0.0-ballot` (`count=1000, offset=0, _limit=10000`, with and without `displayLanguage=en` / `excludeNested=false`). Also resolves the multi-system whole-LOINC ordering divergence previously observed on `hl7-eu/hdr` (`medicalTestResult-eu|2.0.1`) in Wave A.
- **Root Cause**: `ImEUValueSetAllSnomedLoinc` composes two whole-system includes: `http://loinc.org` followed by `http://snomed.info/sct`.
  - Because the compose spans two code systems, `provider_selects(n)` (`src/engine/expand/mod.rs:1835`) returns `false`, so `direct()` (`src/engine/expand/mod.rs:1719`) invokes `usual_whole_page()` → `Edition::usual_whole_ids()` → `Edition::walk_from_roots()` (`src/edition/paging.rs:336`) whenever `fhirsmith_expansion_order` is enabled.
  - In `tx/sqlite-v2/provider.js:756-759`, `_roots()` checks `if (S.hierarchy && S.closure != null)` (explicit-closure hierarchies such as LOINC, where `property.closure_from` points to `ancestor`) and starts from `ord.walk` (`ix_order.walk`, starting with numeric LOINC terms `100000-9`, `100001-7`, … — matching Classic JS `tx/cs/cs-loinc.js:815` `this.allKeys`).
  - Previously, `Edition::walk_from_roots()` only branched on `self.whole_active_only()` (SNOMED CT) and otherwise initialized `roots = (1..=self.total)` in raw `concept.id` order, where `loinc-2.83.db` stores LOINC Parts (`id=1: LP100001-9`, `id=2: LP100003-5`, …) first.
  - As a secondary consequence, because the global Uzbek LOINC supplement (`https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz|2.82`) supplements numeric LOINC terms (`100063-7`…) and not `LP100*` Parts, Rust also omitted `used-supplement: https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz|2.82` on the two `displayLanguage=en` expansions.
  - *(Default mode check: when `fhirsmith_expansion_order == false`, `usual_whole_ids()` returns `Ok(None)` and `sql_page_ids_ordered()` at `src/edition/paging.rs:784` already reads `ix_order.walk` directly, so default mode is unaffected and consistent.)*
- **Fix (`src/edition/paging.rs`)**: In `walk_from_roots()`, when `self.catalog().closure.is_some()`, initialize `roots` from `self.order_blocks("walk", 0, walk_len)?` when `self.walk` is present (falling back to `self.order_blocks("ids", 0, self.total)?` and then `1..=self.total`), matching `tx/sqlite-v2/provider.js:756-759`. Also guard `slot == 0` in the walk loop against corrupt zero IDs.
- **Regression Test**: `edition::paging::tests::usual_whole_walk_uses_stored_walk_for_explicit_closure_editions` in `src/edition/paging.rs` (builds an offline synthetic `tx-terminology/1` edition with explicit `closure_from` where raw IDs place `LP*` before numeric codes while `ix_order.walk` places numeric codes first; verifies `fhirsmith_expansion_order = true` full/paged/`active_only` walks, `fhirsmith_expansion_order = false` default mode, and `ix_order.ids` fallback when `ix_order.walk` is absent).
- **Live Re-Verification (`hl7-eu/imaging-r5`, R5)**: All 3 `ImEUValueSetAllSnomedLoinc` `$expand` calls shifted to **100.00% byte-for-byte parity with PR `#489` `2d7451db`** (`100000-9..100899-4` exact order, exact `used-supplement: loinc-supplement-uz|2.82` on the two `displayLanguage=en` calls); `eu-imaging-r5` functional TX diffs dropped `3` → **`0 / 228`**, QA XML **`139 / 139 (0 diffs)`**, Rust elapsed **`112.9s` vs JS `123.3s`**.

---

## 4. Detailed Triage of All 3 Remaining Post-Fix Functional TX Diffs (0 Rust Bugs)

| Category | IG(s) | TX Diffs | QA Diffs | Classification | Root Cause & Exact Evidence |
|---|---|---:|---:|---|---|
| **1. SNOMED Designation Tie-Break Order** | `hl7-eu/eps` (`2` `$lookup`) | 2 | 0 | **Cosmetic Tie-Break Order (Not a Rust Bug)** | On `CodeSystem/$lookup` for `http://snomed.info/sct#714628002` (`Prediabetes`, `5/5` designations) and `http://snomed.info/sct#609328004` (`Allergic disposition`, `6/6` designations), both servers return the exact same `display`, exact same non-designation parameters, and 100% identical designation multisets (`sort_keys=True` verified). Intentional RF2 `item.id` tie-break order (`tests/answers_task243_editions.rs`). |
| **2. JS `diagnostics` Trace Field on 422 `OperationOutcome`** | `ehealthsuisse/ch-epr-fhir` (`1` `$expand`) | 1 | 0 | **Cosmetic JS `diagnostics` Trace Field** | On `422 CODESYSTEM_NOT_ENUMERABLE` (`http://hl7.org/fhir/ValueSet/mimetypes` / `urn:ietf:bcp:13`), both servers return identical HTTP `422`, `severity: error`, `code: not-supported`, `details.text`, `tx-issue-type`, and `operationoutcome-message-id`; JS additionally populates `issue[0].diagnostics` (`"0ms tx-op\n2ms start working..."`). |

---

## 5. Verification & Cleanup

Files changed on branch `task268-pub-wave-b` (strictly within initial + approved `#337` exclusive ownership, zero overlap with `task268-qas-50ig`):
- `src/edition/paging.rs` (Bug P4 fix + offline deterministic inline regression test)
- `docs/review/t268-publisher-wave-b.md` (this report)

Quality gates verified under `flock -o /home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` with `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task268/target-shared`, `RUSTFLAGS="-C debuginfo=0"`, `CARGO_INCREMENTAL=0`:
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings)
- `cargo test --locked -p fhirsmith-next --lib --test core --test regressions --test fuzz_regressions --test editions`: PASS (**980 passed, 0 failed** — `504 lib` incl. `usual_whole_walk_uses_stored_walk_for_explicit_closure_editions` + `91 core` + `34 editions` + `58 fuzz_regressions` + `293 regressions`)

Cleanup verified:
- Deleted ALL cloned IG repos (`task268/pub-b-repos/`), publisher build/work/result dirs & temp binary (`task268/pub-b-work/`), and temp detached JS worktrees (`js-classic-pub-b`, `js-v2-pub-b` + `git -C .../task204/js worktree prune`).
- Verified `0` listeners on ports `19740..19769`.
