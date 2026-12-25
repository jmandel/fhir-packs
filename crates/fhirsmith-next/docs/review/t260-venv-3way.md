# Task 260 Track B: Validator-Envelope Cross-Product Mutator (`venv`) & 3-Way Differential Sweep

## Executive Summary

We built a new seed-driven, combinatorial differential mutator — **`validator_envelope_deep`** (CLI alias **`venv`**, implemented in [`crates/tx-fuzz/src/adv_validator_envelope.rs`](../../crates/tx-fuzz/src/adv_validator_envelope.rs)) — and wired **3-way live Oracle execution** (`--profile aligned16`, `--js-v2-root`) into [`crates/tx-fuzz/src/main.rs`](../../crates/tx-fuzz/src/main.rs) and [`crates/tx-fuzz/src/server_pair.rs`](../../crates/tx-fuzz/src/server_pair.rs).

Every case is executed simultaneously against all three servers configured on the exact **16-edition 1-to-1 aligned matrix** (`SNOMED Intl 2026-07-01 [!]`, `Intl 2025-02-01`, `US 2025-09-01`, `NL 2026-09-30`, `UK 2026-10-21`, `Test 2025-09-09`, `LOINC 2.83 [!]`, `2.82`, `RxNorm 03022026 [!]`, `CPT 2023`, `NDC 20261117`, `ICD-11 2026-01 MMS+ICF+Entity`, `OMOP 20240716`, `UNII 2024-06-22`, plus R3/R4/R5 core + THO `7.5.0`):

1. **Oracle**: Classic JS `origin/main` (`604b9c39`, PR `#499`, SNOMED v21 `.cache` with `mmap`, classic `loinc:`/`cpt:`/`ndc:`/`icd11:`/`omop:`/`unii:` + pre-PR-#489 `rxnorm-v2:`)
2. **Candidate 1**: PR `#489` `sqlite-v2` JS (`eb98d1dc`, unified `sqlite-v2:` over `editions-r4dev-final/*.db`)
3. **Candidate 2**: Rust `fhirsmith-next` (baseline `server-t259` @ `35b31df`, then post-fix on `task260-venv-mutator`)

Across **1,076 live 3-way cases** (**538 cases** on `seed=20270301` + **538 cases** on fresh unseen `seed=20270302`, spanning **R3, R4, and R5** in **JSON + XML**, **3,228 live HTTP calls**):

- **Baseline Rust (`server-t259`) vs Classic JS Oracle (`seed=20270301`)**: `418 / 533` (`78.42%`) strict exact — exposing **115 unexplained diffs** (`112` semantic, `2` HTTP `200 vs 400` status diffs, `1` parameter-order diff), including **18 `result` true/false flips** and **6 `$expand` membership count bugs**, isolating **8 genuine Rust bugs** across `src/engine/validate.rs`, `src/engine/compose.rs`, `src/catalog.rs`, and `src/catalog/edition_maps.rs`.
- **Post-Fix Rust vs Classic JS Oracle (`seed=20270301`)**: jumped from `418 / 533` (`78.42%`) → **`510 / 533` (`95.68%` strict exact: `498` byte-exact, `12` canonical-exact)**, **`0` status diffs**, **`0` order diffs**, **`0` `$expand` diffs**, **`0` `result` flips**, and **`0` remaining Rust bugs** (all 23 remaining diffs are the documented upstream JS bug in `check-codings.js:69` where JS fails to strip `|version` when matching ConceptMap target systems).
- **Fresh Unseen Seed (`seed=20270302`)**: **`511 / 534` (`95.69%` strict exact: `499` byte-exact, `12` canonical-exact)**, **`0` status diffs**, **`0` order diffs**, **`0` remaining Rust bugs** (again, all 23 remaining diffs are upstream JS `check-codings.js:69`).
- **PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS Oracle (`604b9c39`)**: **`538 / 538` (`100.00%`) exact on `seed=20270301`** and **`538 / 538` (`100.00%`) exact on `seed=20270302`** (`1,076 / 1,076` total, **`0` divergences**).

---

## 3-Way Parity Summary Table

| Run & Seed | Cases (R3/R4/R5, JSON+XML) | PR `#489` `sqlite-v2` JS vs Classic JS Oracle | Rust vs Classic JS Oracle (Strict Exact / Valid) | Rust vs Classic JS Status / Order Diffs | Non-CM Rust Diffs | Genuine Rust Bugs Remaining |
|---|---:|---:|---:|---:|---:|---:|
| **Baseline** (`server-t259`, `seed=20270301`) | 538 | **538 / 538** (`100.00%`) | 418 / 533 (`78.42%`) — `412` byte / `6` canon | `2` status / `1` order | 92 | **8** |
| **Post-Fix** (`task260-venv-mutator`, `seed=20270301`) | 538 | **538 / 538** (`100.00%`) | **510 / 533** (`95.68%`) — `498` byte / `12` canon | `0` status / `0` order | **0** | **0** |
| **Fresh Unseen** (`task260-venv-mutator`, `seed=20270302`) | 538 | **538 / 538** (`100.00%`) | **511 / 534** (`95.69%`) — `499` byte / `12` canon | `0` status / `0` order | **0** | **0** |

*(In `seed=20270301`, `5` cases were excluded as documented `UPSTREAM_JS_BUG:080_duplicate_valueset_version_check_issue`; in `seed=20270302`, `4` cases were excluded for the same documented upstream JS issue. All `23` remaining semantic diffs in both post-fix runs are `cm-xcoding-*` cases where Rust correctly strips `|version` when checking ConceptMaps while both Classic JS and PR `#489` JS miss the map due to `tx/workers/check-codings.js:69`.)*

---

## Mutator Architecture (`validator_envelope_deep` / `venv`)

[`crates/tx-fuzz/src/adv_validator_envelope.rs`](../../crates/tx-fuzz/src/adv_validator_envelope.rs) synthesizes realistic, adversarial HL7 FHIR Validator envelopes across **R3 (`/r3`), R4 (`/r4`), and R5 (`/r5`)** in both **JSON** (`application/fhir+json`) and **XML** (`application/fhir+xml`, using release-valid `valueUri` on R3 vs `valueCanonical` on R4/R5 and release-valid `ConceptMap` schemas), covering **5 endpoints** (`/ValueSet/$validate-code`, `/CodeSystem/$validate-code`, `/ValueSet/$expand`, `/ValueSet/$batch-validate-code`, `/CodeSystem/$batch-validate-code`), **18 parameters**, and **4 orthogonal axes**:

1. **Axis 1 — Multi-level Grouping ValueSet Trees (`grouping-3lvl-*`, `grouping-2lvl-isect-*`)**:
   - 2- and 3-level `compose.include[].valueSet` graphs of 3–7 interdependent ValueSets passed via `tx-resource`, mixing explicit child `system` + `version` pins (SNOMED US/UK/NL, LOINC `2.82`, inline CS `2.0.0`), unversioned parents, union vs intersection (`compose.include[].valueSet` array), and cross-level `compose.exclude` — tested on both `$validate-code` and `$expand`.
2. **Axis 2 — Global Validator Envelope Parameters**:
   - Injects conflicting, matching, and unrelated `system-version`, `check-system-version`, `force-system-version`, `default-to-latest-version`, `lenient-display-validation`, `mode=lenient-display-validation`, `activeOnly`, `inferSystem`, `displayLanguage` (`en`, `en-US`, `fr-LU`, `nl-NL`, `de-DE`, `es`), and `Accept-Language`.
3. **Axis 3 — Multi-Coding `CodeableConcept` Cross-Products (`mcc-*`)**:
   - Combines valid member coding A with fault codings B/C (different system not in VS + conflicting `system-version`, different version of same system, unknown CodeSystem with/without code, known system missing code, inactive code, wrong display, retired synonym) + `text`, across order permutations.
4. **Axis 4 — Double-Fault & Triple-Fault Combinations**:
   - Unknown CodeSystem × missing `code` (`CodeSystem/$validate-code` & `ValueSet/$validate-code`)
   - Unknown CodeSystem version (`RxNorm 05052025`, `LOINC 9.99`, `SNOMED .../20990101`, inline `9.9.9`) × missing/valid/inactive `code`
   - Non-member code × inactive SNOMED synonym / deprecated inline designation / wrong display / non-English `displayLanguage`
   - Version-mismatched national-edition-only SNOMED codes (US/UK/NL-only under `system-version: Intl`) × 4 ValueSet shapes (`whole`, `enum`, `filter`, `group`)
   - Untagged ValueSet `compose.include.concept.display` × non-English `displayLanguage` (SNOMED, inline multilingual CS, BCP-47)
   - Cross-coding `ConceptMap` checks on multi-coding `CodeableConcept` with versioned `system|version` codings (inline R3/R4/R5 ConceptMaps + built-in `ConceptMap/102` + implicit LOINC `http://loinc.org/cm/sct`)
   - `$batch-validate-code` mixing 4 heterogeneous envelopes per batch on both `/ValueSet/$batch-validate-code` and `/CodeSystem/$batch-validate-code`.

---

## All 8 Genuine Rust Bugs Discovered & Fixed

All 8 bugs were confirmed against Classic JS (`604b9c39`), fixed surgically, covered by **8 permanent offline deterministic regression tests** in [`tests/answers_task260_venv.rs`](../../tests/answers_task260_venv.rs), and verified at `0` remaining Rust bugs on both `seed=20270301` and unseen `seed=20270302`:

1. **Partial `system-version` / `force-system-version` failed to narrow to a more detailed installed coding version (`src/engine/validate.rs`, `src/catalog.rs`)** — *9 baseline diffs, 5 `result: false != true` flips*:
   - *Root cause*: `validate.rs` only narrowed `declared_version` (ValueSet include version) when the coding's installed version was more detailed (`view.version_matches`), ignoring `default_version` (`system-version`) and `force_version` (`force-system-version`). When `system-version` specified edition-only `http://snomed.info/sct/900000000000207008` and the coding specified `.../version/20260701`, Rust resolved the edition-only rule to `.../version/20250201` (last loaded) and emitted a bogus `VALUESET_VALUE_MISMATCH_CHANGED` error that flipped valid codings to `result: false`.
   - *Fix*: Narrow `base_criteria = force_version.or(selected_overload).or(declared_version).or(default_version).or(check_version)` to `submitted_installed` whenever `view.version_matches(s, criteria, submitted)` holds (matching `validate.js:245`), and preserve more-detailed `v` over partial `force-system-version` in `View::version` (`src/catalog.rs`).

2. **Conflicting default `system-version` rules not rejected with HTTP 400 `SYSTEM_VERSION_MULTIPLE_DEFAULT` on grouping ValueSets (`src/engine/validate.rs`)** — *2 baseline `STATUS_DIFF` (`200 vs 400`)*:
   - *Root cause*: `validate.rs` skipped `view.version_rule_conflict(...)` whenever `node.is_some()`, assuming `compose.rs` checked every clause. For grouping ValueSets whose root only imports child ValueSets with explicit versions, `compose.rs` saw explicit versions on every leaf, whereas `validate.js:1112-1113` calls `findCodeSystem(c.system, topLevelVsVersion, params)` on the root ValueSet and rejects multiple conflicting `system-version` rules for `c.system` with HTTP 400 `SYSTEM_VERSION_MULTIPLE_DEFAULT`.
   - *Fix*: Call `view.version_rule_conflict(s, top_level_vs_version)?` on `ValueSet/$validate-code` using the root ValueSet's direct include version for `s`.

3. **`$expand` dropped `compose.exclude` across multi-level grouping ValueSets when `!doing_version` and exclude version differed from child include version (`src/engine/compose.rs`)** — *6 baseline `$expand` diffs*:
   - *Root cause*: In `Node::excluded_written` and `Node::excluded_many`, Rust only ignored version differences between an included member (`2.0.0` from a pinned leaf ValueSet) and an unversioned parent `exclude` (`1.0.0` via `system-version`) when `self.versions_match` was true, omitting `!self.doing_version` (unlike `Node::identity` and Classic JS `expand.js:993`). Excluded concepts (`shared-b`) leaked into the expansion (`total: 7` instead of `6`).
   - *Fix*: Rebind excluded keys to the exclude clause's version whenever `self.versions_match || (!self.view.is_validation() && !self.doing_version)` in `excluded_written`, and allow `!self.doing_version` in `excluded_many`.

4. **Non-member coding display fallback missed inactive SNOMED descriptions under foreign `displayLanguage` (`src/engine/validate.rs`)** — *12 baseline diffs*:
   - *Root cause*: For non-member codings, `known_nonmember_display` only checked active `f.designations()`, missing inactive SNOMED descriptions stored in `view.status_display_terms(...)`. Classic JS (`validate.js:1371`) checks non-member displays with `activeOnly = false` and `defLang = 'en'`, so an inactive English SNOMED synonym on a non-member code under `displayLanguage = fr-LU`/`de-DE` should not emit a spurious `NO_VALID_DISPLAY_AT_ALL` warning.
   - *Fix*: Also consult `view.status_display_terms(s, ver(&version), code)?` in `known_nonmember_display`.

5. **Untagged ValueSet `compose.include[].concept[].display` not treated as a language-neutral candidate display (`src/engine/validate.rs`)** — *54+ baseline diffs, 13 `result` true/false flips*:
   - *Root cause*: Classic JS (`worker.js:323` + `designations.js`) adds an untagged ValueSet `concept.display` as a language-neutral (`language = null`) display designation at the **end** of the concept's designations (so it matches any requested `displayLanguage`, contributes to `displayCount`, appears untagged at the end of `Wrong Display Name` choice lists, and yields to exact-language displays such as BCP-47 `en` when `displayLanguage = en`). Rust previously omitted it from `localized` checks and `resource_choices`, inserted it at index 0 tagged `(en)` in `allowed`, still fell into `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`/`ERR`, and let untagged VS displays override `en`-tagged BCP-47 displays.
   - *Fix*: Treat `override_concept.display()` consistently as a trailing untagged `(vsd, None)` display across `acceptable`, `valid_default_fallback`, `resource_choices`, `allowed`, `display_unavailable`, and BCP-47 `display` selection.

6. **Unknown CodeSystem version with `activeOnly`-excluded inactive code emitted `x-caused-by-unknown-system` and a spurious display error (`src/engine/validate.rs`)** — *2 baseline diffs*:
   - *Root cause*: When `activeOnly = true` excluded an inactive concept (`ok === false` in JS) on a coding carrying an unknown version (`20990101`), `unknown_marker` only checked `c.outside || c.missing_code` (omitting `c.excluded_inactive`), emitting `x-caused-by-unknown-system` instead of `x-unknown-system`; Rust also ran display validation against the default edition even though `report_unavailable` was true (whereas `validate.js:1249` looks up the coding's unknown version and skips display checks).
   - *Fix*: Include `c.excluded_inactive` in `unknown_marker` and clear display issues when `checked.excluded_inactive && report_unavailable`.

7. **Unknown CodeSystem version on a whole-system include with an unknown code omitted `Unknown_Code_in_Version` (`src/engine/validate.rs`)** — *3 baseline diffs*:
   - *Root cause*: `report_unavailable` short-circuited before emitting `Unknown_Code_in_Version` even on whole-system includes (`{"system": "http://www.nlm.nih.gov/research/umls/rxnorm"}`), whereas `validate.js:1925` checks the whole-system include against the resolved default version (`03022026`) and reports `Unknown_Code_in_Version` alongside `UNKNOWN_CODESYSTEM_VERSION`.
   - *Fix*: Only short-circuit on `report_unavailable` for non-whole-system includes (`!node.is_some_and(|n| all_snomed(n) || whole(n))`).

8. **Two additional surgical parity fixes (`src/engine/validate.rs`, `src/catalog/edition_maps.rs`)** — *1 baseline `ORDER_ONLY_DIFF` + 2 cross-coding `http://loinc.org/cm/sct` diffs*:
   - *Single-coding version-mismatch parameter ordering (`validate.rs`)*: Set `checked.found = true` when a version-mismatched code is found in `supplied_version`, aligning parameter ordering with `validate.js:1401` (`ORDER_ONLY_DIFF`: `1 → 0`).
   - *Implicit LOINC→SNOMED ConceptMap lookup (`src/catalog/edition_maps.rs`)*: In `View::edition_maps`, `into_loinc` called `edition(None)` (`self.version`, which honored a request's `system-version: http://loinc.org|2.82`) instead of `self.unhinted_version(system, None)` (server default LOINC `2.83`), missing `http://loinc.org/cm/sct` cross-coding checks (`TRANSLATION_WARNING_OTHER`) when a request also carried `system-version: http://loinc.org|2.82` (matching `provider.js:findImplicitConceptMaps`).

---

## PR `#489` `sqlite-v2` JS (`eb98d1dc`) vs Classic JS Oracle (`604b9c39`) Findings

Across all **1,076** complex multi-axis validator envelopes (`seed=20270301` + `seed=20270302`, R3 + R4 + R5, JSON + XML) on the 16 aligned editions:

- **Result**: **`1,076 / 1,076` (`100.00%`) strict exact parity** (`0` semantic diffs, `0` status diffs, `0` order diffs, `0` server errors).
- **Shared upstream JS bug (present identically in both Classic JS `604b9c39` and PR `#489` JS `eb98d1dc`)**:
  - `tx/workers/check-codings.js:69` passes `dest = system + '|' + version` literally into `cm.providesTranslation()`, failing to match `ConceptMap.group.target = system` whenever the target coding carries a `version`. This accounts for **100% of the 23 remaining Rust-vs-JS diffs** in both seeds (`15` inline ConceptMaps across R3/R4/R5 + `8` built-in `ConceptMap/102` cases on R4/R5), where Rust correctly strips `|version` and emits `TRANSLATION_WARNING_NOMAP` / `TRANSLATION_WARNING_OTHER`.

---

## Verification & Quality Gates

All checks run under `flock /home/jmandel/hobby/.agent-scratch/fhirsmith-next/heavy.lock` using `CARGO_TARGET_DIR=/home/jmandel/hobby/.agent-scratch/fhirsmith-next/task260/target-shared` with `RUSTFLAGS="-C debuginfo=0" CARGO_INCREMENTAL=0`:

- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test -p tx-fuzz --locked`: PASS (`182 / 182` unit tests, including `adv_validator_envelope::tests`)
- `cargo test --test answers_task260_venv --test ig_dual_run_fixes --lib --locked`: PASS (`8 / 8` + `5 / 5` + `491 / 491` unit tests)
- 3-way `tx-fuzz run --profile aligned16 --families venv --releases r3,r4,r5 --scale 4`:
  - `seed=20270301`: `510 / 533` Rust-vs-Classic exact (`0` non-CM diffs, `0` Rust bugs); `538 / 538` PR `#489` vs Classic exact
  - `seed=20270302`: `511 / 534` Rust-vs-Classic exact (`0` non-CM diffs, `0` Rust bugs); `538 / 538` PR `#489` vs Classic exact
