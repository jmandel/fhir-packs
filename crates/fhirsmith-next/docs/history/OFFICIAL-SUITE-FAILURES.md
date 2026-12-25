# Official suite failures (tasks 71 to 77)

Every case of the official tx-ecosystem suite that did not pass on `main` `4a76fa2`, by cause.

- Baseline: `../.agent-scratch/fhirsmith-next/runs/task69b/official-coord70`. R4 had 1,630 passes, 143 failures and 79 runner errors; R5 had 1,647 passes, 142 failures and 79 runner errors. The cases are the same on both releases, except that `bugs/undefined` fails on R4 only and the runner skips `bugs/sct-msg-5` on R4 and `bugs/sct-msg-4` on R5.
- After the fixes on `task/71`: see [Result](#result). Task 72 fixed the two code gaps task 71 left: see [Task 72](#task-72). Task 73 moved the suite to runner 7.0.6 in tight mode ([Task 73](#task-73)); task 74 added the data the `tx.fhir.org` mode needs ([Task 74](#task-74)). Task 75 closed behaviour gaps no official case covers ([Task 75](#task-75)). Task 76 added `errors_for_invalid_codes` ([Task 76](#task-76)); task 77 made listed codes and filters in one include a union and re-ran the Publisher replay ([Task 77](#task-77)).
- Per-case lists: `../.agent-scratch/fhirsmith-next/runs/task71/fails-r4.txt` and `fails-r5.txt` hold the first failing assertion of each case (`scripts/allfails.py`). `scripts/show.py SUITE/CASE [RUN]` prints the request, the fixture and the server's answer.

## Accepted exceptions

Decided by Josh on 2026-11-20: these 36 cases (per release) do not need to pass. Everything else in the suite is expected to pass.

- `omop` (27): no OMOP edition is loaded.
- Estonian SNOMED CT edition (6): `ecosystem-ee-in`, `-ee-excluded-code`, `-ee-excluded-filter`, `-cc-ch-in-ee-out`, `-cc-ch-out-ee-in`, `-cs-ee-good`. The edition is not installed.
- `bugs/cpt-1000`, `bugs/cpt-100` (2): the fixtures expect FHIRsmith's 1,000-code cap; this server does not cap.
- `bugs/sct-ver` (1): the fixture expects one exact list of installed SNOMED CT versions.

Classes: **missing data** (the fixture needs an edition or package this manifest does not load), **unimplemented feature**, **wrong answer** (the server answers, differently from FHIRsmith), **runner defect** (the Java runner fails or changes the answer before it compares it), **runner too old** (the cases need a newer runner than the one used), **owner decision** (a manifest or policy choice already made or left to the owner).

## Table

Counts are per release. They are the same on R4 and R5 unless the row says otherwise.

| Suite | Cases | Cause | Class | Fixed here |
|---|---:|---|---|---|
| `compare`, `related2` | 61 (28 + 33) | `ValueSet/$compare` did not exist; the runner raised an error on the 404. | unimplemented feature | yes, all 61 (`ef28fe7`) |
| `ndc` | 55 | NDC is served from a 2021-11-01 fragment CodeSystem; the fixtures expect a full NDC edition (version 20261117) and FHIRsmith's NDC provider, which accepts 10- and 11-digit codes. | missing data | yes, all 55, in task 74 (NDC 20261117 edition) |
| `omop` | 27 | No OMOP edition or provider: `https://fhir-terminology.ohdsi.org` is an unknown system. Includes `translate-loinc-implicit` and `-bad`, which translate OMOP codes to LOINC. | missing data | no |
| `tx.fhir.org` (17), `bugs` (3), `translate-check` (2) | 22 | The fixtures expect SNOMED CT International 20260701 as the default edition; the manifest's default is 20250201. The `bugs` cases are `sct-parse`, `sct-parse-pc` and `sct-msg-4` (R4) or `sct-msg-5` (R5). | owner decision | yes, all 22, in task 74 (20260701 is the default) |
| `snomed` (`snomed-translate-edition-*`) | 9 | Translation from an extension edition to an edition it depends on (`<edition version>?fhir_cm=edition/<module>`) was not implemented. | unimplemented feature | yes, all 9, in task 72 (`af3ecd8`) |
| `snomed` (`snomed-translate-loinc*`) | 6 | The implicit map of a module's alternate identifiers (`<edition version>?fhir_cm=11010000107`, SNOMED CT to LOINC and back) was not implemented. | unimplemented feature | yes, all 6 (`98a18bd`) |
| `snomed` (5), `loinc` (5), `simple-cases` (3), `overload` (1), `icd-11` (4) | 18 | Cases whose fixture offers two answers (`200` or `4xx`). Runner 7.0.5 throws a NullPointerException before it sends the request; these suites declare `"runner" : "7.0.6"`. | runner too old | all 18 pass with runner 7.0.6 in tight mode; see [Task 73](#task-73) |
| `icd-11` | 4 | Generic error shapes: `$lookup` of an unknown system or version had no `details.coding`; an unknown `displayLanguage` got a warning instead of a 400; `$expand` of an unknown value set carried a message id the fixture does not allow. | wrong answer | yes, all 4 (`2e7de0e`) |
| `ecosystem` (`ee-*`, `cc-*`, `cs-ee-good`) | 6 | The Estonian edition (`http://snomed.info/sct/11000181102`) is not installed. | missing data | no; tx.fhir.org does not load it either (see [Task 74](#task-74)) |
| `ecosystem` (`ch-excluded-code`, `ch-excluded-filter`) | 2 | A coding that is not in the value set was reported with the version it resolved to, not the version the request gave. | wrong answer | yes, both (`3572e4c`) |
| `supplement-url` (`expand-v2`) | 1 | No warning for a request supplement that has the url of the code system it supplements. | wrong answer | yes (`93d7292`) |
| `supplement-url` (`expand-v1`, `expand-v1-use-supplement`) | 2 | The same missing warning. The server now returns it as an expansion issue, but the command-line runner scrubs the `expansion-issue` extension from every answer before it compares (hapifhir/org.hl7.fhir.core#2880). | wrong answer, then runner defect | server side yes (`93d7292`); both pass in tight mode; see [Task 73](#task-73) |
| `supplement-url` (`validate-v2`) | 1 | For an include pinned to version 2.0.0, which exists only as a same-url supplement, the server validated against 1.0.0 (display and version from 1.0.0) instead of reporting `CODESYSTEM_CS_NO_SUPPLEMENT` with no display. | wrong answer | yes, in task 72 (`76d9a6b`) |
| `errors` (`unknown-system-version`) | 1 | For an unknown system the value set includes, a versioned coding gave `UNKNOWN_CODESYSTEM_VERSION_NONE`; FHIRsmith reports `UNKNOWN_CODESYSTEM` and adds the version sentence to the message. | wrong answer | yes (`d37cce6`) |
| `tx.fhir.org` (`snomed-translate`) | 1 | `$translate` with a SNOMED CT association map lacked `used-system`, `used-conceptmap`, the versioned map url and the target display. It also needs the 20260701 default edition. | wrong answer, then owner decision | wrong answer yes (`a8a0a47`); passes in task 74 |
| `bugs` (`cpt-1000`, `cpt-100`) | 2 | FHIRsmith caps a CPT expansion at 1,000 codes and lists codes in source order. The local CPT policy is uncapped. The launcher's CPT tolerances (`--native-cpt-catalog`, [docs/history/ECOSYSTEM-QA.md](ECOSYSTEM-QA.md)) were not used in these runs. | owner decision | no |
| `bugs` (`sct-ver`) | 1 | The list of valid SNOMED CT versions in the message names the installed editions, which differ from FHIRsmith's. The list also has a `(no version)` entry. | missing data, then owner decision | no; what it would take is in [Task 74](#task-74) |
| `bugs` (`sct-ver-ex`) | 1 | US edition 20260901 is not installed. | missing data | yes, in task 74 |
| `bugs` (`undefined`), R4 only | 1 | The R4 manifest's VSAC value set pins CDCREC 1.2. The fixture expects 1.3. R5 loads an unpinned copy and passes. | missing data | yes, in task 74 (R4 loads the same copy as R5) |
| `bugs` (`ndc`) | 1 | The NDC fragment (version 2021-11-01, code inactive); the fixture expects NDC 20261117. | missing data | yes, in task 74 |

The rows add up to 222 cases on R4 (143 + 79) and 221 on R5 (142 + 79, without `bugs/undefined`).

### Totals by class (R4)

| Class | Cases | Fixed here |
|---|---:|---:|
| unimplemented feature | 76 | 67 in task 71, 9 in task 72 |
| missing data | 92 | 0 |
| owner decision | 25 | 0 |
| runner too old | 18 | 18 pass with runner 7.0.6 in tight mode (task 73) |
| wrong answer | 11 | 8 pass in task 71, 1 in task 72; 2 more fixed in the server but dropped by the runner; both pass in tight mode (task 73) |

No wrong answer is left that the runner checks. `tx.fhir.org/snomed-translate` is counted under owner decision, since its wrong answer is fixed and only the default edition is left. Missing data is 55 + 27 + 6 + 1 + 1 + 1 + 1. The owner-decision count is 22 + 2 + 1. On R5 there is no `bugs/undefined`, so missing data is 91 and the total is 221.

## Verified and inferred

Verified:
- The 22 default-edition cases: a full run with `default_code_system_versions` set to International 20260701 in a scratch manifest (`runs/task71/official-sctdefault`, baseline binary) passes all 22 on both releases and changes no other case. `tx.fhir.org/snomed-translate` passes the same way with this branch (`runs/task71/official-tx1`).
- The 18 runner errors are the cases with `"http-code": "200|4xx"` in `test-cases.json`, and every one ends in the runner's NullPointerException (`fails-r4.txt`).
- The dropped `expansion-issue` extension: the server's raw answer to `supplement-url-expand-v1` (`runs/task71/official-su1/official-r4/conversions/r4/supplement-url/supplement-url-expand-v1.response.json`) has the extension and the contained OperationOutcome. The runner's copy (`actual/`) keeps the contained resource and drops the extension. A direct request for `-v1-use-supplement` (`runs/task71/resp2.json`) has the extension too.
- Missing editions: the server's list of valid SNOMED CT versions has no Estonian edition and no US 20260901 (`bugs/sct-ver`, `ecosystem-cs-ee-good`). The R4 VSAC value set `2.16.840.1.113883.1.11.14914` includes CDCREC `version: 1.2`; the R5 copy has no version.
- NDC: the manifest loads `NDC-packages-20211101-fragment.json`; `bugs/ndc` answers version 2021-11-01 where the fixture has 20261117, and 12 `ndc-lookup-*` cases get 404 for codes that are not in the fragment.

Inferred, not checked case by case:
- That every one of the 55 `ndc` cases fails only on data. The failures are 404s for codes outside the fragment, extra parameters from inactive concepts and version differences. None was traced to a code path.
- That `ecosystem-cc-ch-in-ee-out` and `-cc-ch-out-ee-in` fail only because the Estonian edition is missing. Each involves an Estonian coding; the differences are the extra parameters an unknown edition produces.
- That the two-outcome cases would pass with a runner that can pick either fixture. Earlier work passed `overload/expand-enum-bad` against its 4xx fixture alone ([docs/history/VALIDATION-PARITY.md](VALIDATION-PARITY.md)); the others were not rerun that way.

## Proposals for what is not fixed

Both code gaps task 71 left (edition translation, supplement version in an include) are fixed in task 72; see [Task 72](#task-72).

### Data and owner decisions

- Default SNOMED CT edition: setting International 20260701 as the default (`default_code_system_versions` in `config/replay.local.json`) turns 22 cases (23 with this branch) into passes on both releases. It also changes the default for replay, so the owner should decide.
- NDC, OMOP, the Estonian edition and US 20260901: need edition files. OMOP and full NDC also need providers; FHIRsmith has `tx/cs/cs-omop.js` and `tx/cs/cs-ndc.js`.
- CPT: the uncapped policy and the reviewed tolerances are in [docs/history/ECOSYSTEM-QA.md](ECOSYSTEM-QA.md) and [docs/history/UPSTREAM-ISSUES.md](UPSTREAM-ISSUES.md).
- `bugs/undefined` (R4): use the unpinned VSAC copy on R4 as on R5, or keep the package as published.

## Result

Branch `task/71` at `bbc6a7e`, full run `../.agent-scratch/fhirsmith-next/runs/task71/official-final`, per-case diff against the baseline in `runs/task71/diff-final.txt` (`scripts/diff.py`):

| Release | Before (pass / fail / runner error) | After |
|---|---|---|
| R4 | 1,630 / 143 / 79 | 1,705 / 129 / 18 |
| R5 | 1,647 / 142 / 79 | 1,722 / 128 / 18 |

On each release, 75 cases go from failing to passing: `compare` 28, `related2` 33, `snomed-translate-loinc*` 6, `icd-11` 4, `ecosystem-ch-excluded-*` 2, `errors/unknown-system-version` 1, `supplement-url-expand-v2` 1. The diff lists 27 `compare` names because `related-systems` occurs twice. Four cases still fail with a different answer: `supplement-url-expand-v1` and `-v1-use-supplement` (the warning the runner drops), `tx.fhir.org/snomed-translate` (now differs in the default edition only) and `omop/omop-lookup-code2` (the unknown-system error now names its tx-issue-type). No case goes from passing to failing.

## Task 72

Branch `task/72`: `76d9a6b` (supplement version in an include) and `af3ecd8` (edition translation). Full run `../.agent-scratch/fhirsmith-next/runs/task72/official-final`, per-case diff against `runs/task69b/official-coord71` in `runs/task72/diff-final.txt`:

| Release | Before (pass / fail / runner error) | After |
|---|---|---|
| R4 | 1,705 / 129 / 18 | 1,715 / 119 / 18 |
| R5 | 1,722 / 128 / 18 | 1,732 / 118 / 18 |

On each release the same 10 cases go from failing to passing: the 9 `snomed-translate-edition-*` cases and `supplement-url-validate-v2`. No other case changes, in result or in detail.

### Supplement version in a value set include

When the version a coding is looked up in (the coding's, else the include's) is only a supplement with the code system's url, the answer reports `CODESYSTEM_CS_NO_SUPPLEMENT` before `UNKNOWN_CODESYSTEM_VERSION`, both on `Coding.system`, does not look the code up (no display) and echoes the version asked for (FHIRsmith validate.js, the `provS` branch for a code the value-set check could not confirm). The summary message is the two texts in sorted order, as FHIRsmith sorts it. Code: the unavailable-binding branch of `inspect` in `src/engine/validate.rs`.

### Edition translation

A port of FHIRsmith `editionDependency`, `findImplicitConceptMaps` and `translateToEdition` (tx/cs/cs-snomed.js), in `src/edition/expression/to_edition.rs` and `src/catalog/edition_maps.rs`. The dependency comes from the edition's `moduleDependencies` (`cs_config`, now read into `Config::module_dependencies`); the map is offered when the source names an edition by version and the target is `http://snomed.info/sct|<edition URI[/version/date]>` that it depends on, or by URL (`<version>?fhir_cm=edition/<module>`). Unlike the other implicit maps it is offered whether or not it has an answer, so `used-system` is reported with "No translations found", and a top-level-only ancestor gives `TRANSLATE_SCT_EDITION_TOP_LEVEL_ONE`/`_MANY` as the message. The MRCM domain rules use FHIRsmith's `applicableDomainRules` (`src/edition/expression/mrcm.rs`). The attribute domain refset is 723561005, not 723604009 as the task 71 proposal said.

The two questions the proposal named, settled before the code was written:

- (a) The stored normal forms can be compared as keys. FHIRsmith's key is the minimal rendering of the normal form built from the stored form. Every stored `concept_normal_form.nf` in the 9 installed SNOMED CT editions (1,225,098 rows) parses with FHIRsmith's own parser and renders back, minimal, to the same string, so the stored string is that key (`runs/task72/scripts/nf_roundtrip.js`, results in `runs/task72/nf/summary.txt`). FHIRsmith's sqlite-v2 engine, which reads the same files, compares the column directly. One limit, the same in FHIRsmith: the canonical sort orders groups by their first attribute only, so a definition can be stored in two orders. Per edition 0 to 7 sets of stored forms differ only in group order (International 20260701: 7; test edition: 0). Two such concepts are not found equivalent, by FHIRsmith or here.
- (b) Every installed SNOMED CT edition carries the MRCM attribute domain rows: 143 to 152 rows over 127 to 135 attributes, 37 to 42 of the rows with `grouped` 0, and in the test edition 79 rows over 65 attributes, 6 with `grouped` 0, among them both laterality rules (`runs/task72/mrcm-summary.txt`).

Tests: `include_version_that_exists_only_as_a_supplement` (`src/engine/tests.rs`), `test_edition_translates_to_the_international_edition` (`to_edition.rs`, test edition file). Gate 254 of 254 (252 before), clippy 9.

Not checked: an edition translation between installed editions other than the test edition (US to International, say) against a running FHIRsmith; the official suite has only the test-edition cases.

## Task 73

The 20 cases above that the runner could not judge: the 18 two-answer cases and `supplement-url-expand-v1` / `-v1-use-supplement`. Runs under `../.agent-scratch/fhirsmith-next/runs/task73`; runner source checked out there at tags 7.0.5 and 7.0.6 (`src/core-7.0.5`, `src/core-7.0.6`, org.hl7.fhir.core).

### Causes

**Two-answer cases, runner 7.0.5.** `TxTester.runTest` (7.0.5, line 1236-1237) takes the expected file with `chooseParam(test, "response", modes)`, which looks for `response:{mode}` and then `response`. A two-answer test has `response:200` and `response:4xx` and no `response`, so the name is null and `TxTestData.loadFile` (line 91) fails in `Utilities.path` with the NullPointerException in the logs. This happens before the request is sent (the server receives nothing for these cases), so it fails for every server. Runner 7.0.6 (released 2026-11-13) reads the choice with `TxTestResponses` and picks the expected file from the status the server returns (`ExpectedResponse.select`). The test cases document the form (`input/pagecontent/testcases.md`, `http-code` and `response:{code}`) and the five suites that use it give `"runner" : "7.0.6"`; the changelog of the tests says the form needs 7.0.6.

**Dropped `expansion-issue`, every runner version, command line only.** Before comparing, `TxTester.expand` calls `TxTesterScrubbers.scrubValueSet(vs, tight)`, which removes every extension with an absolute URL that is not on a fixed list, unless `tight` is set. `expansion-issue` is not on the list (7.0.5, 7.0.6 and core master). The `txTests` command always builds the tester with `tight = false` (`TxTestsCommand.call`); the validator's server mode, `/txTest`, builds it with `tight = true` (`TxTestHTTPHandler.ServerTxTester`). So on the command line every fixture that expects `expansion-issue` fails for every server: the 2 `supplement-url` cases, and the `200` answers of the two-answer cases. The upstream fix is open: hapifhir/org.hl7.fhir.core#2880 and PR #2881 (2026-11-20, adds `expansion-issue` to the list). The server's raw answer had the extension where the fixture has it (`expansion.extension`, `valueReference` `#oo1`), so there was nothing to change in the server.

### How FHIRsmith runs these cases

FHIRsmith's CI (`tx/tests/test-runner.js`) downloads the latest validator release, starts it as a server with `-txTests`, and runs each case through `/txTest` sessions, so in tight mode. It runs the whole suite three times; the third run switches its `errorsForInvalidCodes` setting, so each two-answer case is run both ways. Its CI on `main` at `fac6657` (2026-11-20, run 44722283296) passes `tests/tx/test-cases.test.js`, which includes these cases. The runner version that run used is not in its log; the latest release then was 7.0.6.

### Remedy

1. Runner 7.0.6 (`../.agent-scratch/fhirsmith-next/validator/7.0.6/validator_cli.jar`, SHA-256 `2686590539f0b3ba7683149b25d78249f6886c04e2c326e884c5049d8947df89`) in place of 7.0.5. Full run `runs/task73/official-cli706` against `runs/task69b/official-coord72` (same binary, same manifest): on each release 11 cases go from runner error to pass and 7 from runner error to fail (`diff-cli706.txt`). No other case changes, in result or in detail. The 7 fails each have one difference, `missing property extension` at `.expansion`; the comparison collects every difference (`setCollectAll(true)`).
2. Tight mode, `tools/ecosystem_official.py --tight`: runs the same jar's `TxTester` through `tools/txtests_tight/TxTestsTight.java`, which repeats `TxTestsCommand.call` with `tight = true`, as server mode does. Nothing in the jar is changed. Full run `runs/task73/official-tight706`: the 7 and the 2 `supplement-url` cases pass, on both releases; no other case changes, in result or in detail (`diff-cli-vs-tight.txt`). Tight mode is stricter, since it keeps every extension the server returns.

No checker of our own is needed: the official comparison judges all 20.

| Release | 7.0.5 (pass / fail / runner error) | 7.0.6 | 7.0.6 tight |
|---|---|---|---|
| R4 | 1,715 / 119 / 18 | 1,726 / 126 / 0 | 1,735 / 117 / 0 |
| R5 | 1,732 / 118 / 18 | 1,743 / 125 / 0 | 1,752 / 116 / 0 |

### The 20 cases

The answer the server gives, from a direct request to the main binary on each release (`runs/task73/status20/out.txt`), and the verdict of runner 7.0.6 on the command line and in tight mode. The same on R4 and R5.

| Case | Server answer | 7.0.6 | 7.0.6 tight |
|---|---|---|---|
| `simple-cases/simple-expand-enum-bad` | 422, `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `simple-cases/simple-expand-enum-invalid` | 422, `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `simple-cases/simple-expand-isa-invalid` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `overload/expand-enum-bad` | 422, `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `loinc/loinc-expand-enum-bad` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `loinc/loinc-expand-enum-invalid` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `loinc/loinc-expand-enum-invalid-check-digit` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `loinc/loinc-expand-isa-invalid` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `loinc/loinc-expand-isa-invalid-check-digit` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `snomed/snomed-expand-enum-invalid` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `snomed/snomed-expand-enum-invalid-check-digit` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `snomed/snomed-expand-isa-invalid` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `snomed/snomed-expand-isa-invalid-check-digit` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `snomed/snomed-expand-in-invalid` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `icd-11/expand-adhoc-enum-uri` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `icd-11/expand-adhoc-isa-uri` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `icd-11/expand-adhoc-bad-code` | 200 with `expansion-issue` | fail, extension scrubbed | pass |
| `icd-11/expand-pcs-uri-form` | 422, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | pass (4xx) | pass |
| `supplement-url/supplement-url-expand-v1` | 200 with `expansion-issue`, `CODESYSTEM_CS_SUPP_SAME_URL` | fail, extension scrubbed | pass |
| `supplement-url/supplement-url-expand-v1-use-supplement` | 200 with `expansion-issue`, `CODESYSTEM_CS_SUPP_SAME_URL` | fail, extension scrubbed | pass |

All 20 answers match the fixture for the answer the server chose. None is a server failure.

Limits:
- Each two-answer case is judged only on the answer the server gives. The server has no setting to give the other one, so it is not run both ways, as FHIRsmith runs it. (Task 76 adds the setting, `errors_for_invalid_codes`, and runs it both ways.)
- The server is not consistent between code systems: an enumerated code that does not exist gets 422 for a code system loaded as a resource (`simple`, `overload`) and 200 with a warning for LOINC, SNOMED CT and ICD-11. Filters on a code that does not exist get 422 for all. The tests allow both answers, so this costs no case. If one rule is wanted, that is a separate change.

### Running the suite now

`tools/ecosystem_official.py --validator ../.agent-scratch/fhirsmith-next/validator/7.0.6/validator_cli.jar --tight ...` gives the result that FHIRsmith's own CI gives. Without `--tight` it is the plain `txTests` command line. Once a release includes core PR #2881, the two should agree on these cases. `runs/task73/scripts/official.sh` is `runs/task69b/scripts/official.sh` with the jar (`VALIDATOR`), extra wrapper arguments (`WRAPPER_ARGS`) and the baseline manifest as parameters.

## Task 74

Branch `task/74`, on `main` `64035c0`: four commits, one per item, so each can be merged alone. The data and manifest changes are in [docs/edition-providers.md](../edition-providers.md) (how each edition is built, its source and its hashes).

| Commit | Change | Cases per release |
|---|---|---|
| `c36761a` | Default SNOMED CT edition International 20260701, with its `.words` and `.ordinals` sidecars | 22 (17 `tx.fhir.org`, `snomed-translate`, `bugs/sct-parse`, `sct-parse-pc`, `sct-msg-4` on R4 or `sct-msg-5` on R5, `translate-check/loinc-cc-sct-confirmed`, `-other`) |
| `a5a3a21` | US Edition 20260901, from `sct_us_20260901-21.cache` | 1 (`bugs/sct-ver-ex`) |
| `d6e6010` | R4 VSAC race value sets as tx.fhir.org serves them | 1 on R4 (`bugs/undefined`) |
| `40ee9ae` | NDC 20261117 edition (`tools/convert_ndc_edition.py`) and three generic `cs_config` keys | 56 (`ndc` 55, `bugs/ndc`) |

Full run `../.agent-scratch/fhirsmith-next/runs/task74/official-final` (runner 7.0.6, tight mode), per-case diff against `runs/task73/official-tight706` in `runs/task74/diff-final.txt`:

| Release | Before (pass / fail / runner error) | After |
|---|---|---|
| R4 | 1,735 / 117 / 0 | 1,816 / 36 / 0 |
| R5 | 1,752 / 116 / 0 | 1,832 / 36 / 0 |

81 cases go from failing to passing on R4 and 80 on R5. No case goes from passing to failing. `bugs/sct-ver` still fails, with a different list of versions. Still failing on both releases: `omop` 27, the six Estonian `ecosystem` cases, `bugs/cpt-1000`, `bugs/cpt-100` and `bugs/sct-ver`.

Gate 255 of 255 (254 before, plus `ndc_edition_answers_eleven_digit_codes_and_lists_in_fhirsmith_order`), clippy 9. No test changed its expectation: the tests open edition files directly and do not read the replay manifest, so the new default changes none of them.

Start-up, one start each, same binary (`runs/task74/scripts/measure.sh`): main's manifest 16.99 s and 16.81 s to ready, 856,192 KiB and 854,760 KiB resident; this branch's manifest 18.34 s, 853,696 KiB.

### R4 race value set (`bugs/undefined`)

VSAC republished the 20240606 version of 2.16.840.1.113883.1.11.14914 on 2026-04-29 without the CDCREC version its include had (`version: 1.2`). The `us.nlm.vsac#0.24.0` package, still the newest on packages.fhir.org and packages2.fhir.org, has the 2024 copy. tx.fhir.org serves the new copy on both releases, with the same bytes for R4 and R5 (`runs/task74/vsac`). The R4 manifest now reads the files the R5 manifest already read. The package's CDCREC 1.2 CodeSystem is still loaded, so a request for 1.2 still finds it.

### Estonian edition (report only)

- The six cases name the edition by URI only (`http://snomed.info/sct/11000181102`, no date); `cs-ee-good` accepts any version (`$url$`).
- tx.fhir.org does not load it. Its TerminologyCapabilities lists eight SNOMED CT editions, none Estonian (`runs/task74/ee/txfo-tc.json`). It still answers: `CodeSystem/$validate-code` for 49436004 in that edition returns version `http://snomed.info/sct/11000181102/version/20260530` (`txfo-validate.json`). The tx registry resolves the edition to the CSIRO Ontoserver (`https://tx.ontoserver.csiro.au/fhir`, `reg-resolve.json`), and FHIRsmith forwards a request for a code system it does not hold to a server the registry names (`tx/ecosystem-resolver.js`). So tx.fhir.org probably forwards these requests. This is inferred: its answer lists the parameters in a different order from Ontoserver's and TEHIK's, so the forwarding was not confirmed. Ontoserver and TEHIK (`https://term.tehik.ee/fhir`, the server the registry calls authoritative for the edition) both answer with version 20260530.
- Not in the public bucket (`runs/task74/bucket.txt`, 37 objects), and no FHIRsmith cache of it was found. Whether the release is publicly downloadable was not checked; national SNOMED CT extensions are normally distributed by the national release centre to licensees.
- To pass these cases this server would need either the Estonian edition (20260530) or forwarding to another server, as FHIRsmith does.

### `bugs/sct-ver` (report only)

In the `tx.fhir.org` mode the expected message lists the versions tx.fhir.org has (`messages-tx.fhir.org.json`); they are also what its TerminologyCapabilities lists today:

| Edition | Version in the message | Installed after task 74 | In the bucket |
|---|---|---|---|
| Netherlands `11000146104` | 20260930 | yes | yes |
| LOINC extension `11010000107` | 20261021 | yes | yes |
| US `731000124108` | 20240301, 20250901, 20260901 | yes | yes |
| UK `83821000000107` | 20261021 | **no** (20230412 is installed); yes since task 83, which replaces 20230412 | yes, `sct_uk_20261021-21.cache`, 1,791,871,280 bytes |
| International `900000000000207008` | 20250201, 20260701 | yes | yes |
| Test edition `xsct/31000003106` | 20250909 | yes | yes |

The server lists 23 entries: those nine versions without UK 20261021, plus `(no version)` and 14 versions the message does not have (Netherlands 20240930, Belgium 20231115, Switzerland 20230607 and 20260607, Australia 20230731, Spain 20250510, Sweden 20231130, Denmark 20250930, US 20230301 and 20250301, IPS 20241216, UK 20230412, International 20240201 and 20240801). The message must match exactly, so installing UK 20261021 is not enough: the case passes only if the manifest also drops those 14 editions, which the replay corpus uses, and the `(no version)` entry goes. That is an owner decision. The fixture's generic message (other modes) names a different set again (Netherlands 20240930, Switzerland 20230607, Denmark 20260331 and others), so no one manifest passes both.

## Task 75

Branch `task/75`, on `main` `5af6cf3`: behaviour gaps task 74 left that no official case covers. FHIRsmith is `origin/main` `fac66577` (`tx/cs/cs-ndc.js` and the providers below) and, for the answers, tx.fhir.org (R4, 2026-11-20), which runs FHIRsmith; a version difference between the two was not checked. Probes: `runs/task75/scripts/battery.py` and `sweep.py` (results `battery-*.json`, `sweep-*.json`).

| Commit | Change |
|---|---|
| `4a60ceb` | `code-type = 11-digit` lists the 11 digit codes; an alias answered as written is decided by its `alias.literals` in filters (generic, no NDC file change) |
| `e31b942` | `cs_config` `filter.supported`: filters the edition does not understand are `FILTER_NOT_UNDERSTOOD` errors; NDC rebuilt as `ndc-20261117-b.db` with cs-ndc.js's filters |
| `2675f8e` | test of an enumerated include with 11 digit codes and of the whole-system order |
| `946336f` | report: unknown codes in an include (below) |

No official case covers these: the full run `runs/task75/official-final` (runner 7.0.6, tight) has R4 1,816 / 36 / 0 and R5 1,832 / 36 / 0, the same as `runs/coord/official-coord74`, with no case changing (`runs/task75/diff-final.txt`). Gate 258 of 258 (255 and three NDC tests), clippy 9.

### Filters an edition does not understand

`$expand` (and `$validate-code` with the same include) of one include with one filter. "None": 200 and no codes (`result` false). "422": `not-supported`, on this server `Unsupported filter property …` before task 75, on FHIRsmith `FILTER_NOT_UNDERSTOOD` (`The filter "P op V" is not understood or supported`).

| Edition | Filter | This server before task 75 | FHIRsmith | Task 75 |
|---|---|---|---|---|
| any sqlite edition, CPT, resource-loaded (v3-ActCode, administrative-gender) | property the code system does not have (`foo = x`) | 422 | 422 | NDC now has FHIRsmith's message and message id; the others keep theirs |
| NDC | 31 reported properties without a filter in cs-ndc.js (`description`, `synonym`, `product`, `trade-name`, the FDA ones, …) | none | 422 | fixed: 422 (`filter.supported`) |
| NDC | `kind in package`, `code-type = 12-digit`, `inactive = maybe`, `category regex B.*` | none or codes | 422 | fixed: 422 |
| NDC | `concept is-a 0006-5084`, `code = 0006-5084-01` | codes | 422 (cs-ndc.js has no `concept` filter) | fixed: 422 |
| LOINC | each of the 43 stored properties `= x` | none | none (all are in cs-loinc.js `propertyList`) | — |
| LOINC | `STATUS = x` (not a status) | none | 422 (`statusKeys`) | not changed: an unknown value, not property |
| LOINC | `COMPONENT exists maybe`, `COMPONENT generalizes …` | 422 | 422 | — |
| SNOMED CT | `semanticTag = disorder`, `inactive = maybe` | 422 | 422 (`inactive = maybe`: 500 `Invalid filter value` on `$expand`, 422 on `$validate-code`) | — |
| SNOMED CT | `module`, `definitionStatusId`, `effectiveTime` `=` a stored value | codes (532,454 for `module = 900000000000207008`) | 422 (only `moduleId`) | not changed: this server supports more |
| SNOMED CT | `effectiveTime = 20020131` | none (stored as `2002-01-31`) | 422 | not changed (same property as above) |
| SNOMED CT | attribute (`363698007`, `1142135004`, …) `= x` | none | 500 `Invalid concept ID: x` | not changed: FHIRsmith answers with an exception, not `FILTER_NOT_UNDERSTOOD` |
| RxNorm | `SUPPRESS = O`, `SUPPRESS exists true`, `TTY exists true`, `concept is-a 161` | codes | 422 (`=`/`in` only; no `SUPPRESS`) | not changed: this server supports more |
| RxNorm | each of the 34 relationship properties `= x` (no `CUI:` or `AUI:` prefix) | none | 422 (`#isRelValue`) | not changed: an unknown value, not property |
| ICD-11 MMS | `classificationCode`, `classKind`, `parent`, `notSelectable`, `residual`, `blockId`, `codeRange`, `browserUrl` `=`, `concept = 1A00` | codes where a value exists (`classificationCode = 1A00`: 1) | 422 (only `concept` `is-a`/`descendent-of`) | not changed: this server supports more |
| ICD-11 Foundation | `classKind = category` and the other MMS properties (declared, no values) | none | 422 | not changed: the same filters list codes on MMS; restricting ICD-11 to FHIRsmith's two filters is an owner decision |
| ICD-11 MMS | `code = x` / `code = 1A00` | none / 1 code | none / 422 | FHIRsmith inconsistent: a `code` filter naming an unknown code is answered with nothing before the provider is asked |
| resource-loaded | `parent = X`, `child = X`, `parent exists true` without a declared property; `concept generalizes AMB`, `concept descendent-leaf` | codes or none (from the concept nesting; none on a flat system such as administrative-gender) | 422 (`child exists` accepted) | not changed: this server supports more |
| resource-loaded | `status exists true` (declared) | codes | `$expand` 200 none, `$validate-code` 422 | FHIRsmith inconsistent |
| resource-loaded | `notSelectable`, `deprecated`, `status`, `inactive` `= x`, not declared | 422 | 200: none, `inactive = x` lists all four gender codes | FHIRsmith lenient (cs-cs.js `knownProperties`) |

So the one case of a property FHIRsmith rejects and this server answered with nothing for every value was NDC's reported but unfiltered properties; they are now errors. The other "none" answers are unknown values of filterable properties (LOINC `STATUS`, RxNorm relationships, SNOMED CT attributes) or properties this server filters on and FHIRsmith does not (ICD-11 Foundation, undeclared `parent`). Neither was changed.


### Unknown codes in a value set include (report only)

What `$expand` answers for an include that lists a known code and one the code system does not have, and for a concept filter (`is-a` and the like) on a code it does not have (`runs/task75/unknown-*.json`):

| Code system | Listed unknown code: this server | Listed: tx.fhir.org | `concept is-a` unknown code: this server | `is-a`: tx.fhir.org |
|---|---|---|---|---|
| LOINC, SNOMED CT, RxNorm, ICD-11 MMS, NDC, CPT (installed editions) | 200, warning `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE` | 200, the same warning | 422 `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | 200, no codes, `expansion-issue` |
| resource-loaded (administrative-gender, v3-ActCode) | 422 `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR` | 200, warning | 422 | 200, no codes, `expansion-issue` |
| internal tables and procedural systems (ISO 3166, UCUM) | 422 `…_ERROR` | 200, warning | not probed | not probed |

FHIRsmith (`origin/main`): `modules.tx.errorsForInvalidCodes` (boolean, default `false`; `tx/README.md`, `config-template.json`, `tx/workers/expand.js` `#unknownListedCode`, `#filterNamesUnknownCode`, `#unknownCode`) decides both cases the same way for every code system, in the expand worker, before a provider is asked. `false`: the code is left out (a filter on it makes the include add no codes) and the expansion carries an `expansion-issue` with a warning (`VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE`, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE`). `true`: 422 with the `_ERROR` message id. A code missing from a fragment or example code system is only ever a warning. It applies to value sets an `$expand` imports, not to `$validate-code`, which says the value set is not valid (`VALUESET_INVALID_FOR_VALIDATION`). The filters checked are `is-a`, `descendent-of`, `child-of`, `descendent-leaf`, `generalizes`, `=` on `concept` or `code`, and `in` when any code of its list is unknown. tx.fhir.org runs with `false` (every probe above). FHIRsmith's CI runs the official suite a third time with the setting switched (`tx/tests/test-runner.js` `setForcedCaching`), so both settings pass it there.

This server behaves as `true` except for codes listed against an installed edition (`src/engine/expand.rs` `MissingListed` for `uses_native_edition` systems, the `_ERROR` branch for the others; `src/engine/compose.rs` `diagnose` for filters). An incomplete code system answers a listed unknown code with 422 `Incomplete CodeSystem … cannot establish whether …` (from the code; not probed), where FHIRsmith warns. The 18 official two-answer cases (`200|4xx`) accept either; runner 7.0.6 judges them on the status returned (11 × 422, 7 × 200, [Task 73](#task-73)).

Proposal (implemented in [Task 76](#task-76)): a manifest setting `errors_for_invalid_codes`, default `false` as in FHIRsmith and tx.fhir.org, read in one place for both cases. With `false`, `MissingListed` covers every code system that can decide code absence, not only installed editions, and a fragment or example code system warns instead of failing; `diagnose` in `compose.rs` marks the clause as selecting nothing (the `selects_nothing` path the SNOMED CT `in` check already has) and records a `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE` warning instead of returning the error. With `true`, the installed editions also answer a listed unknown code with the 422 the other systems give now. `$validate-code` is unchanged in both. Then run the official suite once with each setting, as FHIRsmith's CI does; with `false`, the 11 two-answer cases now judged on their 422 fixture would be judged on their 200 fixture, whose warning text this server would have to match.

## Task 76

Branch `task/76`, on `main` `00a4c9b`: the proposal at the end of [Task 75](#task-75). The manifest setting `errors_for_invalid_codes` (default `false`; [DEPLOYMENT.md](../../DEPLOYMENT.md)) is read in one place, `View::unknown_code` (`src/catalog.rs`), which answers for a code system whether a code a value set names and the code system does not have is an error (`true`, and the code system can decide code absence) or a warning (`false`, or a `fragment` or `example` code system), or that the code system cannot say (`not-present`, unknown), which the selection reports as before. Both cases use it:

- A listed code: `MissingListed` (`src/engine/expand.rs`) now checks every include whose code system can say, not only installed editions; an internal table, a procedural system or a CodeSystem resource leaves the code out with the `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE` warning, or fails with `…_ERROR`, as an installed edition does. The direct listed-ordinals path gives the same answer.
- A concept filter: `unknown_filter_codes` (`src/engine/compose.rs`), which replaces the expansion branch of `diagnose`, checks the filters FHIRsmith checks (`=`, `is-a`, `descendent-of`, `child-of`, `descendent-leaf`, `generalizes` on `concept` or `code`, and `in` when any code of its list is unknown; `filterConceptCodes` in `tx/workers/expand.js`). With `false` the include is dropped, as the SNOMED CT `in` check already did, and a `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE` warning is noted on the node (`Node::unknown_codes`), after warnings for the include's own unknown listed codes; `MissingListed` puts the notes and the listed codes into one OperationOutcome in compose order, each once (`system|version#code`, `system|version#property op value`), as FHIRsmith's `unknownCodes` map does. With `true`, `…_FILTER_UNKNOWN_CODE_ERROR`. The validation branch of `diagnose` is unchanged, so `$validate-code` answers the same with either setting.

Before this change the server behaved as `true` except for listed codes of installed editions, which warned; `=` and `in` (other than SNOMED CT) were not checked; a fragment answered a listed unknown code with 422 `Incomplete CodeSystem …`.

### Official suite

Runner 7.0.6, tight, against `runs/coord/official-coord75` (`runs/task69b/scripts/diff.py`; `runs/task76/diff-final.txt`):

| Setting | R4 (pass / fail / runner error) | R5 |
|---|---|---|
| main (coord75) | 1,816 / 36 / 0 | 1,832 / 36 / 0 |
| `false` (`runs/task76/official-false`) | 1,816 / 36 / 0 | 1,832 / 36 / 0 |
| `true` (`runs/task76/official-true`) | 1,816 / 36 / 0 | 1,832 / 36 / 0 |

No case changes result or detail in either setting. The 18 two-answer cases pass in both; the fixture that judged each, from the runner's `comparison` files (`runs/task76/fixtures-18.txt`), is the same on R4 and R5:

| Case | main | `false` | `true` |
|---|---|---|---|
| `simple-cases/simple-expand-enum-bad`, `-enum-invalid`, `-isa-invalid`; `overload/expand-enum-bad` | 4xx | 200 | 4xx |
| `loinc/loinc-expand-enum-bad`, `-enum-invalid`, `-enum-invalid-check-digit` | 200 | 200 | 4xx |
| `loinc/loinc-expand-isa-invalid`, `-isa-invalid-check-digit` | 4xx | 200 | 4xx |
| `snomed/snomed-expand-enum-invalid`, `-enum-invalid-check-digit` | 200 | 200 | 4xx |
| `snomed/snomed-expand-isa-invalid`, `-isa-invalid-check-digit`, `-in-invalid` | 4xx | 200 | 4xx |
| `icd-11/expand-adhoc-enum-uri`, `expand-adhoc-bad-code` | 200 | 200 | 4xx |
| `icd-11/expand-adhoc-isa-uri`, `expand-pcs-uri-form` | 4xx | 200 | 4xx |

So with `false` all 18 are judged on their 200 fixture (warning text, message id and `expansion-issue` placement match), and with `true` all 18 on their 4xx fixture, as FHIRsmith's CI runs them.

### Probes against tx.fhir.org

`runs/task76/scripts/probe.py`: 51 `$expand` requests, an include listing a known and an unknown code, or a concept filter on an unknown code, for LOINC, SNOMED CT, RxNorm, NDC, ICD-11 MMS, CPT, v3-ActCode, administrative-gender, ISO 3166, UCUM, and CodeSystem resources sent as `tx-resource` (`complete`, `fragment`, `example`, `not-present`, unversioned), plus excludes, imports and several unknown codes in one value set. tx.fhir.org runs with `false`. On R4 and R5, 38 of 51 answers are identical to this server's with `false` (`runs/task76/cmp-r4.txt`, `cmp-r5.txt`; all four answers side by side in `runs/task76/probe-table.md`). The 13 that differ:

| Probe | tx.fhir.org | This server (`false`) |
|---|---|---|
| RxNorm listed, `is-a`, `in` (3) | the code system named `…/rxnorm|??` in the warning | `…/rxnorm|03022026` |
| `is-not-a` unknown code, LOINC and SNOMED CT (2) | 422 `FILTER_NOT_UNDERSTOOD`; 500 `Invalid concept ID` | 422 `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR`, as before (FHIRsmith does not check `is-not-a`) |
| one include with a listed code, an unknown listed code and an `is-a` filter on an unknown code (1) | the listed code, both warnings | no codes, both warnings (concept and filter in one include were an intersection here; since [Task 77](#task-77) a union, as FHIRsmith, and this probe answers the same) |
| an imported value set with an unknown listed code, or `is-a` on one (2) | the import's codes, no warning | the import's codes, with the warning (as this server already did for installed editions; FHIRsmith's nested expander drops its warnings) |
| the same import also naming a system (1) | 422 too-costly after 20 s | 200, the warning |
| `example` CodeSystem as `tx-resource` (2) | 422 `UNKNOWN_CODESYSTEM_EXP` (not loaded) | 200, warning |
| `not-present` CodeSystem as `tx-resource` (2) | 422 `UNKNOWN_CODESYSTEM_EXP` | 422 `Incomplete CodeSystem …` / `No concept data …`, as before |

Not probed against tx.fhir.org with `true` (it runs `false`). From the code (inferred, not observed): with `true` FHIRsmith fails on the first unknown code in compose order; this server checks filters while compiling the compose and listed codes afterwards, so a value set with an unknown listed code in an earlier include and an unknown filter code in a later one gets the filter's `_ERROR` here and the listed code's from FHIRsmith. An exclude naming an unknown code is not reported by FHIRsmith in either setting; here it excludes nothing with `false` and is a 422 with `true`, as before.

### Tests

Gate 260 of 260 (258 and two engine tests: `unknown_codes_in_an_expansion_follow_errors_for_invalid_codes`, `errors_for_invalid_codes_leaves_validation_alone`; the third new check is inside an existing test), clippy 9. Tests whose expectation changed because the default changed:

- `tests/editions.rs` `snomed_in_unions_refset_members_and_rejects_unknown_operands`: an unknown `in` operand is now a warning and no codes by default, 422 with the setting (checked with a second catalog); `not-in` stays 422 in both.
- `tests/editions.rs` `inline_text_expansion_preserves_graph_projection_paging_and_unknown_operands`: `concept is-a` on an unknown SCTID is now 200 with no codes and the warning by default, 422 `code-invalid` with the setting; the unknown concept in ECL stays `invalid`.
- `tests/editions.rs` `native_listed_expansion_reports_one_warning_per_edition_and_code`: expectations unchanged; added the `true` case (422 on the general and the direct path).

The tracked replay manifest `config/replay.local.json` does not set the key, so it runs with `false`. The Publisher replay was re-run in [Task 77](#task-77).

## Task 77

Branch `task/77`, on `main` `91145f9`. Two follow-ups of [Task 76](#task-76). Runs under `../.agent-scratch/fhirsmith-next/runs/task77`.

### Listed codes and filters in one include

An include with both `concept` and `filter` breaks invariant vsd-3, but value sets with one exist. FHIRsmith (origin/main `fac6657`) reads such an include as a union: the include selects its listed codes and also the codes its filters select. Imports limit both halves. The reading is the same everywhere, whether the filter's code is known or not:

- `$expand`, `tx/workers/expand.js` `includeCodes`: the listed codes are added first, checked only against the include's imports. The `filters` passed to `passesFilters` is the empty list declared at the top of the `system` branch (`const filters = []`), so `cset.filter` is never applied to them. Then the `cset.filter` block runs as a separate selection and adds its codes. `#filterNamesUnknownCode` skips only that block, which is why the listed code survived in the task 76 probe.
- Excludes, `excludeCodes`: the listed codes are excluded first, then the codes the filters select.
- `$validate-code`, `tx/workers/validate.js` `checkConceptSet`: a code that is one of the listed codes returns true before the filters are looked at. Otherwise the filters decide.
- The value set's invalid-content messages, `invalidContentMessages`: one per unknown listed code (repeats included), then one per filter naming an unknown code, include by include, for the value set's own includes only.

Probes (`runs/task77/scripts/probe.py`, 16 `$expand` and 19 `$validate-code` requests against a `tx-resource` CodeSystem, LOINC and SNOMED CT; tx.fhir.org answers in `txfo-r4.json` and `txfo-r5.json`) agree with this reading on R4 and R5, with the filter's code known or unknown. Some results: `concept [b]` with `is-a a` gives a, a1, a2, b. `concept [c]` with `kind = x` gives a, b, c. `concept [a1]` with `is-a a` and `kind = x` gives a, a1 (the filters among themselves are still an intersection). An exclude `concept [b]` with `is-a a` removes all four. An import limits both halves. SNOMED CT `concept [404684003]` with `is-a 22298006` gives 132 codes, one more than the filter alone. NDC (separate request, `runs/task77/ndc`): `concept [00006508401, 0006-5084-01, 0006-5084]` with `code-type = 11-digit` lists the three listed codes first, then the filter's codes; `0006-5084` is a product code.

On `main` this server read the include as an intersection. 28 of the 35 probe answers differ from tx.fhir.org on each release (`cmp-main-r4.txt`, `cmp-main-r5.txt`).

This is a coherent rule, so this server now follows it through the general mechanism. `compile` (`src/engine/compose.rs`) turns such an include into two clauses: the listed codes, then the filters. Both share the include's imports and the include's index, so warnings stay in compose order. The filter half's `ConceptList` is empty (`unlisted`). When a filter names an unknown code and `errors_for_invalid_codes` is false, only the filter half is dropped. Expansion, membership, excludes and `$validate-code` all work from these clauses, so they all follow the rule; no code system has a branch of its own. A second change is in validation: `Node::invalid_definition` is now a list. It holds one message per unknown listed code, then one per unknown filter code, for each include, as FHIRsmith reports them. An import's messages are used only when the value set has none of its own. Before, the server gave only the first message, and filter messages came before listed-code messages.

After the change, 34 of 35 answers are identical on each release (`cmp-final-r4.txt`, `cmp-final-r5.txt`; status, codes, total, result, issue ids and texts). The remaining difference is known from task 76: the warning from an imported value set's unknown listed code is kept here, while FHIRsmith's nested expander drops it.

Not changed:

- An include of this kind whose filter selects more than 600,000 codes (NDC `kind = package`) gives 422 `Composition requires materializing more than 600000 keys`, even with `count = 5`. tx.fhir.org returns the page. The same value set written as two includes (`concept`, then `filter`) gave this 422 on `main` too (`runs/task77/ndc/two.json`). The test `ndc_code_type_filters_list_and_check_eleven_digit_codes` asserted the old intersection for such an include. It now checks membership with `$validate-code` instead.
- When a filter names an unknown code, FHIRsmith still reports the code system in `used-codesystem` (with the `system-version` echo), because it adds the parameter before it checks the filter. This server drops the clause, so it reports neither (IKNL #6 below).

No official fixture has such an include (`scripts/scan.py` over the 4,077 JSON files in `runs/task421/txig/tests`). Neither does any recorded Publisher request: `scripts/scan_corpus.py` over all 2,117 builds, 739,323 calls, in `igcorpus/corpus/calls` found none.

Tests: `listed_codes_and_filters_in_one_include_are_a_union` (`src/engine/tests.rs`). Gate 261 of 261 (260 and the new test), clippy 9. Official suite, runner 7.0.6 tight, against `runs/coord/official-coord76`: R4 1,816 / 36 / 0, R5 1,832 / 36 / 0. No case changes (`runs/task77/diff-final.txt`).

### Publisher replay after the default changed

`runs/task77/scripts/replay.sh`. This is the R4 replay of `runs/takeover-review/scripts/replay.sh` plus the R5 leg of `tools/run_status.sh`. It uses the same corpus, builds, references and JS oracle run (`agenda-status-01/js-*`, JS FHIRsmith `32e35f4` on that run's manifest). It ran three binaries on the current `config/replay.local.json`: `pre76` is `main` before task 76 (`f0e4891`), `main` is `91145f9`, and `final` is this branch.

| Run | R4 strict vs JS | R4 strict vs recording | R5 strict vs JS | R5 strict vs recording |
|---|---|---|---|---|
| last recorded R4, `takeover-review/replay-main` (`4748b53`) | 3,472 of 3,534 | 3,071 of 3,479 | — | — |
| last recorded R5, `agenda-status-01` (`6c557fe`) | — | — | 184 of 206 | 170 of 203 |
| `pre76` | 3,215 of 3,534 | 2,858 of 3,479 | 187 of 206 | 164 of 203 |
| `main` | 3,215 of 3,534 | 2,858 of 3,479 | 187 of 206 | 164 of 203 |
| `final` | 3,215 of 3,534 | 2,858 of 3,479 | 187 of 206 | 164 of 203 |

The task 76 default changed two responses, both R4 (`scripts/bodydiff.py`, which masks ports, uuids, timestamps and timings). No label changed. No R5 response changed. `final` answers every call as `main` does.

| Call | Before (`pre76`) | Now (`main`, `final`) | Recording (2026-08-06) | JS oracle (`32e35f4`) | tx.fhir.org, 2026-11-20 |
|---|---|---|---|---|---|
| IKNL `questionnaire-update` #6, `$expand` of `concept in 41000147108` (Dutch edition) | 422 `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR` | 200, no codes, `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE` warning | 500 `The SNOMED CT Concept 41000147108 is not known` | 400, same text | 200, no codes, the same warning; also `used-codesystem` and `system-version`, which this server omits, and Dutch 20260930 where the replay manifest has 20240930 |
| IKNL #7, `$expand` of five imports, one of them the value set above | 422 `…FILTER_UNKNOWN_CODE_ERROR` | 422 `UNKNOWN_CODESYSTEM_EXP` for `urn:oid:2.16.840.1.113883.2.4.3.27.15.5` (a later import) | 500, as #6 | 400, as #6 | identical to this server |

Neither call agrees with the recording or with the JS oracle. Both recorded an older FHIRsmith, from before it checked unknown filter codes. Both agree with current FHIRsmith on tx.fhir.org (`runs/task77/iknl`, `runs/task77/totx`), apart from #6's two parameters and edition. The three IKNL `$validate-code` calls on the same value set (#96, #105, #117) did not change. They cannot be checked against tx.fhir.org one at a time: they depend on value sets uploaded earlier in the session, and tx.fhir.org answers `Unable_to_resolve_value_Set_`.

`tools/adjudicate_publisher.py` now matches this:

- `concept in 41000147108`, `$expand`: #7 is "Historical reference differs from current FHIRsmith". #6 is a "Product compatibility gap", now for the missing `used-codesystem`. The three validations keep the old reason.
- An expansion refused because a listed code or a filter's code is unknown is now "Intentional policy or representation", tagged `errors_for_invalid_codes true`. With the default the code is left out with a warning, so the rule does not fire on this replay: it did not on `pre76`, `main` or `final`. Before, it was counted as a gap.

The vs-JS figure fell from 3,472 to 3,215 on R4 between `4748b53` and `main`. Task 76 is not the cause, since `pre76` already has it. Of the 257 calls that moved from `match` or `recording-differs-from-current-server` to `ours-wrong`, 253 return a different SNOMED CT edition. Task 74 made International 20260701 and US 20260901 the defaults, but the JS oracle run still loads 20250201 and 20250301. The other four come from wording changes made between those commits: the unknown code-system-version message (IKNL #97, #106) and the EDQM search `fullUrl` and `id` (German medication #698, twice). These labels will mean something again only once the JS oracle is re-run on the current manifest (`tools/run_status.sh`). That was not done here.

No other replay is affected by the default. `tools/run_release_replay.sh` replays the same Publisher corpus (its `replay` mode is the run above). Its `full` mode adds `tools/acceptance.py`, whose one 422 expectation is for a missing session layer, not an unknown code, and the official suite.

Runner references: `tools/run_status.sh`, `tools/run_release_replay.sh` and the reproduce commands in `docs/history/ECOSYSTEM-QA.md` passed the 7.0.5 jar (`listed-fast/wt/data/bin`) to `tools/ecosystem_official.py`. That is the official suite runner. They now pass `validator/7.0.6` with `--tight`. The other 7.0.5 mentions in `docs/history/ECOSYSTEM-QA.md` describe earlier recorded runs and are kept. The paging note now covers 7.0.6 too: `TxTesterSorters.java` is the same file in both versions.


## Task 78

Branch `task/78`, on `main` `baf0a13`. Runs under `../.agent-scratch/fhirsmith-next/runs/task78`.

### `used-codesystem` for an include or exclude that selects nothing

FHIRsmith (`tx/workers/expand.js`, origin/main `fac6657`) expands the excludes first, then the includes (`excludeCodes`, then `includeCodes`). For each one with a `system` it finds the code system and adds `used-codesystem` before it imports value sets (`used-valueset`) and before it looks at the listed codes or the filters. So an include or exclude that adds or removes nothing, because a filter names an unknown code or every listed code is unknown, is still reported, and so is the version rule applied to it (the `system-version` echo).

Before this task, with `errors_for_invalid_codes` false, an include or exclude whose filter names an unknown code was dropped while compiling (task 76). The expansion then reported neither its code system, nor its version rule, nor its imported value sets. An include whose listed codes are all unknown was already reported, because that clause is kept. Two other ordering differences applied to every expansion: this server reported the includes before the excludes, and an include's imported value sets before its own code system.

Change (`src/engine/compose.rs`, `src/engine/expand.rs`): a dropped clause is kept on the node (`Node::dropped`, with the position it would have had). It is used only for the report, so it selects nothing. `Node::reported_clauses` lists the excludes, then the includes, in compose order, with the dropped clauses in place. For each clause, the code system is reported before its imports. No code system has a branch of its own.

Probes: `runs/task78/scripts/probe.py`, 21 `$expand` requests. They cover a `tx-resource` CodeSystem, LOINC and SNOMED CT: a filter on an unknown code (`is-a`, `=`, `in`), only unknown listed codes, unknown codes in excludes, an include with an import, two systems in either order, `system-version` for International and for the Dutch module (IKNL #6), and four controls with known codes. Each answer records status, codes, total, every expansion parameter apart from `offset` and `count`, and the issues. tx.fhir.org answers are in `txfo-r4.json` and `txfo-r5.json`.

| Binary | R4 identical to tx.fhir.org | R5 |
|---|---|---|
| `main` (`task77/bin-final`) | 7 of 21 | 7 of 21 |
| this branch (`bin-b`) | 18 of 21 | 18 of 21 |

The comparisons are in `cmp-main-r4.txt`, `cmp-b-r4.txt` and the R5 files. The three differences that remain:

- SNOMED CT exclude with `is-a 999999999`, with and without `system-version` (2 probes): tx.fhir.org answers 500 `The SNOMED CT Concept 999999999 is not known`, because FHIRsmith's provider throws while it excludes. This server excludes nothing and answers 200. Not changed, because the 500 is a provider exception, not a rule.
- IKNL #6 (`concept in 41000147108` with `system-version` for the Dutch module): `used-codesystem` and `system-version` are now reported, as on tx.fhir.org. tx.fhir.org names Dutch 20260930. This server names 20240930, because for a module-only version it takes the last matching edition in manifest order. The replay manifest lists 20260930 before the 20240930 cache import. The JS oracle on the same manifest also answers 20240930 (`runs/task78/jscheck`).

Tests: `used_parameters_name_every_include_and_exclude_excludes_first` (`src/engine/tests.rs`). It covers a dropped include with an import after a kept one, an include whose listed codes are all unknown, a dropped exclude, and a kept exclude. The test fails on `main`.

### Validation of an unknown system whose include states a version

The R4 Publisher replay on the current JS oracle (below) found two calls that were new against JS: IKNL #97 and #106, `ValueSet/$validate-code` of a coding of `urn:oid:2.16.840.1.113883.2.4.3.120.5.3`, an unknown code system that the value set's include pins to version `2019-07-02`. `d37cce6` (an unknown system the value set includes, with a versioned coding) also fired when the version came from the include rather than the coding. The answer then had `UNKNOWN_CODESYSTEM` and both sentences in `message`. At `4748b53`, tx.fhir.org and the JS oracle all give `UNKNOWN_CODESYSTEM_VERSION_NONE` naming `2019-07-02`, whether the coding states no version or the include's version (`runs/task78/scripts/vc97.py`). The rule now requires a version that the coding states and no include of the system that states one (`includes_pin_a_version`, `src/engine/validate.rs`). The official case it was written for, `errors/unknown-system-version`, has an unversioned include and still passes. Test: `unknown_system_the_include_pins_a_version_of`.

Not changed: a coding with version `3` against the include's `2019-07-02`. tx.fhir.org adds `VALUESET_VALUE_MISMATCH` and a three-part message. This server, at `4748b53` and now, gives only the `VERSION_NONE` issue.

### JS oracle on the current manifest

`tools/js_oracle.py` configures the JS FHIRsmith oracle (`engine-pr-fixes/cut`, `32e35f4`) from this server's resolved manifest. It had three gaps on the current `config/replay.local.json`:

- It marked the first SNOMED CT edition in manifest order (International 20250201) as the JS default. The manifest's `default_code_system_versions` names International 20260701. The default for each sqlite-v2 kind is now the edition that `default_code_system_versions` names, else the first one.
- The manifest's NDC 20261117 and ICD-11 MMS, ICF and Foundation 2026-01 editions are sqlite-v2 conversions. The JS branch reads sqlite-v2 only for SNOMED CT, LOINC and RxNorm, so NDC would have stopped the oracle with a KeyError, and ICD-11 would have been handed to the `icd11` provider as a file it cannot read. JS now loads the FHIRsmith database each edition was converted from with its own `ndc:` and `icd11:` providers. The database is named in the edition's provenance `sources` and checked by size and sha256: `runs/task74/dl/ndc/ndc-20261117.db` and `chaos-data/src/icd11-2026-01-b.db` (one file for the three ICD-11 systems).
- US 20260901 needed nothing, because it is already a sqlite-v2 edition.

Nothing had to be downloaded or built. Checked by starting the configured oracle and asking it (`runs/task78/jscheck`, `scripts/jscheck.py`): unversioned SNOMED CT answers 20260701, the US module 20260901, the Dutch module 20240930 (this server gives the same), NDC `0006-5084-01` and ICD-11 `1A00` are found, and LOINC answers 2.83. The JS NDC provider at this commit names the release `2026-11-17`. The Rust edition says `20261117`. No replayed call depends on it: NDC appears only in TerminologyCapabilities.

`tools/run_status.sh` then ran the whole status pipeline on this branch's binary (`runs/status-78c`; commit `617b3fe`, `src` equal to the tip's). [STATUS.md](../../STATUS.md) is regenerated from it by `tools/status_report.py`, and now also says which files JS reads. The pipeline needs a checkout under `~/hobby/` (its paths are relative to the parent directory). It ran from the detached worktree `~/hobby/fhirsmith-next-wt-78s`, with `state/` linked to the main checkout's.

| Run | R4 strict vs JS | R4 vs recording | R5 strict vs JS | R5 vs recording |
|---|---|---|---|---|
| last recorded R4, `takeover-review/replay-main` (`4748b53`, JS run `agenda-status-01`) | 3,472 of 3,534 | 3,071 of 3,479 | — | — |
| last recorded R5, `agenda-status-01` (`6c557fe`) | — | — | 184 of 206 | 170 of 203 |
| task 77 `main` on the old JS run | 3,215 of 3,534 | 2,858 of 3,479 | 187 of 206 | 164 of 203 |
| `runs/status-78`: part A only, current JS | 3,471 of 3,534 | 2,858 of 3,479 | 201 of 206 | 164 of 203 |
| `runs/status-78c`: this branch, current JS | **3,473 of 3,534** | 2,858 of 3,479 | **201 of 206** | 164 of 203 |

JS agrees with the recordings less than before: R4 2,866 of 3,479 (was 3,081) and R5 166 of 203 (was 178). The reason is the same as for this server: most recordings were made on International 20250201. So 213 R4 calls moved from `match` to `recording-differs-from-current-server`.

Against this branch's binary, the replay (`task77/scripts/bodydiff.py` against `task77/replay-final`, `main`'s answers) differs in three R4 bodies: IKNL #6 (part A, now with `used-codesystem` and `system-version`) and IKNL #97 and #106 (the validation fix above). No R5 body differs. The exclude-first order changes no replayed call.

Calls that are `ours-wrong` now and were not in the last recorded run:

| Call | Was | Cause | Done |
|---|---|---|---|
| R4 IKNL #97, #106 `ValueSet/$validate-code` | recording-differs | the `d37cce6` regression above | fixed; both match JS again |
| R5 `silfhirprofileig` #16 `CodeSystem?search`, #17 `CodeSystem/read` of ICD-11 MMS | match | `name` is `ICD11MMS`, where JS and tx.fhir.org give `ICD-11 MMS`. Since the manifest serves ICD-11 from the sqlite-v2 editions (`ac5c9f0`), the resource name is `code_system.name`, the name `$lookup` reports, which `convert_icd11_editions.py` sets to `ICD11MMS` as cs-icd11.js's provider does. FHIRsmith's resource listing takes the factory's name instead (`ICD-11 MMS`, `ICD-11 ICF`, `ICD-11 Foundation`). | not fixed: needs a separate resource name in the edition data (a `cs_config` key, or a column) and rebuilt ICD-11 editions |

Remaining R4 `ours-wrong` (61), by cause:

- 40 `metadata` (CapabilityStatement, TerminologyCapabilities): the two servers describe themselves differently.
- 6 `CodeSystem?search`: catalogue membership or version (cancer-reporting #12, #15, #23; ch-vacd #14; Danish #19; ch-health-dossier #15).
- 10 `ValueSet/$expand`:
  - 5 Danish (#27, #32, #571, #583, #589): this server adds a `version-error` warning that JS does not give.
  - Belgian #113, #114: display, with a different bound edition.
  - Danish #599: order.
  - IKNL #6, #7: JS `32e35f4` predates FHIRsmith's `errorsForInvalidCodes` and answers 400. Current FHIRsmith on tx.fhir.org gives this server's answer (Task 77).
- 5 `ValueSet/$validate-code`: IKNL #96, #105, #117 (the same `concept in 41000147108` value set; JS 422, this server 200), #85 (JS reports `vs-invalid`), #138 (this server adds `version`).

Remaining R5 (5): 3 `metadata` and the two ICD-11 names above.

`tools/adjudicate_publisher.py`: IKNL #6 with `used-codesystem` is now "Historical reference differs from current FHIRsmith".

Gate 263 of 263 (261 and the two new tests), clippy 9. Official suite, runner 7.0.6 tight (`runs/task78/official-final`, against `runs/coord/official-coord77`): R4 1,816 / 36 / 0, R5 1,832 / 36 / 0. No case changes (`runs/task78/diff-final.txt`). STATUS.md's own official run uses the cached `hl7.fhir.uv.tx-ecosystem#current` package (47 suites, 1,808 cases): R4 1,745 passed, 43 failed; R5 1,746 passed, 43 failed.

## Task 79

Branch `task/79`, on `main` `717d14d`. Runs under `../.agent-scratch/fhirsmith-next/runs/task79`.

### Which name FHIRsmith gives where

FHIRsmith has two names for an installed code system. `CodeSystem?url=` and `CodeSystem/x-…` list a factory under the factory's `name()` (`tx/workers/search.js`, `read.js`). `$lookup` reports the provider's `lookupName(languages)` (`tx/workers/lookup.js`). TerminologyCapabilities names no code system. For ICD-11, `cs-icd11.js` has three names. The factory name is `ICD-11 MMS`. The provider's `lookupName` is the linearization title in the first requested language WHO translated it into, else English. The provider's `name()` is `ICD11MMS`, which neither answer reports. The edition stores `ICD11MMS` as `code_system.name`, and this server reported it in both answers. So `$lookup` was also wrong, but no case caught it: the official `icd-11` fixtures accept `$choice:ICD11MMS|ICD-11 for Mortality and Morbidity Statistics$`.

`runs/task79/scripts/names.py` asks each server the same 18 questions. Each is a `CodeSystem?url=` search and a `$lookup` of one code, plain and with `displayLanguage=fr`, for every installed edition kind and every internal provider. The table lists each difference between this server on `main` and the JS oracle on the same manifest (`runs/task79/jsnames`, `32e35f4`) or tx.fhir.org (`names-txfo-r4.json`). In every row below except NDC, the JS oracle and tx.fhir.org give the same name. The LOINC and RxNorm rows differ from tx.fhir.org only in which versions are installed (2.77 on tx.fhir.org; its RxNorm version reads `??`). Their names agree, as do the CPT, BCP 13, RFC 3986, HGVS and ISO 4217 names.

| System | Where | This server on `main` | JS oracle and tx.fhir.org | After this task |
|---|---|---|---|---|
| ICD-11 MMS | resource `name` | `ICD11MMS` | `ICD-11 MMS` | same as FHIRsmith |
| | `$lookup` `name` | `ICD11MMS` | `ICD-11 for Mortality and Morbidity Statistics`; `fr`: `CIM-11 pour les statistiques de mortalité et de morbidité` | same as FHIRsmith |
| ICF | resource / `$lookup` | `ICD11ICF` / `ICD11ICF` | `ICD-11 ICF` / `International Classification of Functioning, Disability and Health (ICF)` (French title for `fr`) | same as FHIRsmith |
| Foundation | resource / `$lookup` | `ICD11FOUNDATION` / `ICD11FOUNDATION` | `ICD-11 Foundation` / `WHO Family of International Classifications Foundation` (French title for `fr`) | same as FHIRsmith |
| SNOMED CT, every edition | resource `name` | `SNOMED CT International Edition`, `SNOMED CT US Edition`, …, `SNOMED CT Test Edition` | `SCT Intl`, `SCT US`, `SCT NL`, `SCT BE`, `SCT AU+`, `SCT es`, …, `SNOMED CT Test Set` (`sqlite-v2/snomed.js` factory, from a module code table) | unchanged |
| SNOMED CT Test Edition | resource `id` | `x-XSCT-31000003106-20250909` | JS `x-SCT-h-t`, tx.fhir.org `x-xSCT-31000003106-20250909` | unchanged |
| NDC | resource `id` | `x-edition-d7938d17…` (no `catalogId`) | `x-ndc` | unchanged |
| UCUM | `$lookup` `name` | `UCUM` | `Unified Code for Units of Measure (UCUM)` | unchanged |
| BCP 47 | resource / `$lookup` | `BCP47` / `BCP47` | `IETF Lang (BCP 47)` / `IETF Lang (BCP 47)` | unchanged |
| ISO 3166, M49, USPS | `$lookup` `name` | `CountryCodes`, `RegionCodes`, `USStateCodes` (the bundled resource's `name`) | `Country Codes`, `Region Codes`, `US State Codes` (the factory name) | unchanged |

SNOMED CT `$lookup` names agree (`SNOMED CT International Edition`, `SNOMED CT US Edition`). JS and this server agree on the LOINC (`LOINC`; `$lookup` `Logical Observation Identifier Names and Codes (LOINC)`), RxNorm (`RxNorm`), NDC (`NDC Codes`) and CPT (`CPT`) names.

The SNOMED CT resource names affect two R4 calls that are already `ours-wrong`, cancer-reporting #23 and ch-vacd #14. Both list every SNOMED CT edition, and JS also gives the Test Edition a different `id`, so fixing the names alone would not make them match. The same `resource.name` key would carry FHIRsmith's SNOMED CT names. That needs new SNOMED CT edition files, about 20 of them, each up to 1 GB, so they were not rebuilt here. The internal providers are not editions, so their names are separate fixes.

### Change

Two optional `cs_config` keys, read for any edition (`src/edition.rs`), are documented in [docs/edition-providers.md](../edition-providers.md#resource-name-and-lookup-name-task-79) as an addition to the shared schema. `resource.name` is the catalog resource's `name`. `lookup.name` = `title` makes `$lookup`'s `name` `code_system.title`, translated by the existing `titles` key for the first requested language (`displayLanguage`, else `Accept-Language`) whose primary subtag it has. Without the keys, both are `code_system.name`, as before. With only `resource.name`, `$lookup` keeps `code_system.name`. No code system has a branch of its own. `tools/convert_icd11_editions.py` writes both keys and takes `--suffix`. The manifest now points at `icd11-{mms,icf,foundation}-2026-01-b.db`, which were rebuilt from the same WHO database. Their tables match the old files except `cs_config` (the two keys) and `provenance.builtAt`. The old files are left in place.

Tests: `tests/edition_names.rs` (`resource_and_lookup_names_follow_cs_config`: no keys, `resource.name` alone, both keys; languages none, `fr-CA`, `de,fr`, `de`) and `tests/editions.rs` `icd11_editions_name_the_resource_and_the_lookup_as_fhirsmith` (the installed files, English and French, all three systems).

After the change, `names.py` against this branch (`names-a-r4.json`, `names-a-r5.json`) gives FHIRsmith's names for all three ICD-11 systems: resource, `$lookup`, `$lookup` in French, and `CodeSystem/x-icd11-mms` on R5. `Accept-Language: es` gives the Spanish title, as tx.fhir.org does. The other rows are unchanged.

### Replay and status run

`tools/run_status.sh` ran from the detached worktree `~/hobby/fhirsmith-next-wt-79s` (commit `3ff82f6`, `state/` linked to the main checkout's, removed afterwards) on `runs/task79/bin-a` (`src` equal to the commit's): `runs/status-79`. [STATUS.md](../../STATUS.md) is regenerated from it.

| Run | R4 strict vs JS | R4 vs recording | R5 strict vs JS | R5 vs recording |
|---|---|---|---|---|
| `runs/status-78c` (task 78) | 3,473 of 3,534 | 2,858 of 3,479 | 201 of 206 | 164 of 203 |
| `runs/status-79` (this branch) | 3,473 of 3,534 | 2,858 of 3,479 | **203 of 206** | **166 of 203** |

Against `status-78c`, this server's replay bodies (`task77/scripts/bodydiff.py`) differ in exactly two calls, R5 `silfhirprofileig` #16 `CodeSystem?search` and #17 `CodeSystem/read`. No R4 body and no status differs. In the ledgers, only those two calls change label, from `ours-wrong` to `match`. Remaining R5 `ours-wrong` are the 3 `metadata` calls. The JS oracle's own answers differ from its previous run in 29 R4 and 8 R5 bodies, among them the CapabilityStatement `date`. That is why the field lists of the `metadata` groups in STATUS.md changed while their labels did not.

Gate 265 of 265 (263 and the two new tests), clippy 9. Official suite, runner 7.0.6 tight (`runs/task79/official-final`, against `runs/coord/official-coord78`): R4 1,816 / 36 / 0, R5 1,832 / 36 / 0. No case differs in any field (`runs/task79/diff-final.txt`). `icd-11` 134, `icf` 70 and `icf-ec` 13 all pass on both releases. STATUS.md's run on the cached ecosystem package: R4 1,745 passed, 43 failed; R5 1,746 passed, 43 failed. These are the same as `status-78c`, and no case differs.

Not done: the SNOMED CT resource names and Test Edition id, the NDC resource id, and the UCUM, BCP 47, ISO 3166, M49 and USPS names in the table above.

## Task 80

Branch `task/80`, on `main` `c30e58c`. Runs under `../.agent-scratch/fhirsmith-next/runs/task80`.

### Every code system both servers serve

`runs/task80/scripts/listall.py` pages through `CodeSystem` with no search parameter and keeps `id`, `url`, `version`, `name`, `title` and `content` of every entry: 2,050 on R4 and 1,438 on R5, on this server and on the JS oracle (same manifest, `32e35f4`, one process per release). `names2.py` asks, for each of the 17 systems an edition or internal provider serves, `CodeSystem?url=` and a `$lookup` of one code for every version listed under an `x-` id (all 22 SNOMED CT editions, the three LOINC versions), plain and with `displayLanguage=fr`: 42 lookups. The same questions went to tx.fhir.org R4. `listdiff.py`, `cmp2.py` and `cmpsearch.py` compare them.

Apart from the rows below, every listed resource has the same id, url, version, name, title and content on both servers, on R4 and on R5, and every `$lookup` gives the same name, version and display. tx.fhir.org agrees with the JS oracle on each row except where noted; its other differences are which versions it has installed (LOINC 2.77, RxNorm `??`, other SNOMED CT editions).

| System | Where | `main` | JS oracle | tx.fhir.org | After this task |
|---|---|---|---|---|---|
| UCUM | `$lookup` `name` | `UCUM` | `Unified Code for Units of Measure (UCUM)` | same as JS | same as FHIRsmith |
| BCP 47 | resource `name` (`x-languages`) and `$lookup` `name` | `BCP47` | `IETF Lang (BCP 47)` | same as JS | same as FHIRsmith |
| ISO 3166, M49, USPS | `$lookup` `name` | `CountryCodes`, `RegionCodes`, `USStateCodes` | `Country Codes`, `Region Codes`, `US State Codes` | same as JS | same as FHIRsmith |
| USPS | `CodeSystem?url=` entry `x-us-states` | `content` `complete` with 62 codes | `not-present`, no codes (a read has them) | same as JS | same as FHIRsmith |
| NDC | resource `id` | `x-edition-d7938d17a11e769b4c961e2728523d77` | `x-ndc` | `x-ndc` | same as FHIRsmith |
| NDC | `version` (resource and `$lookup`) | `20261117` | `2026-11-17` | `20261117` | unchanged: the JS oracle reads its own NDC database, whose `NDCVersion` row is spelled differently (a listed configuration difference in `tools/js_oracle.py`); this server agrees with tx.fhir.org |
| SNOMED CT, 21 editions | resource `name` | `SNOMED CT International Edition`, `SNOMED CT US Edition`, … | `SCT Intl`, `SCT US`, … | same as JS | unchanged, awaiting the owner's decision |
| SNOMED CT Test Edition | resource `id` and `name` | `x-XSCT-31000003106-20250909`, `SNOMED CT Test Edition` | `x-SCT-h-t`, `SNOMED CT Test Set` | `x-xSCT-31000003106-20250909`, `SNOMED CT Test Set` | unchanged, awaiting the owner's decision |
| SNOMED CT 11010000107 (LOINC extension, `sct-loinc-20261021-lo.db`) | resource `name` and `$lookup` `name` | `SNOMED CT edition 11010000107` | `SCT Unknown Edition`, `SNOMED CT Unknown Edition` | `$lookup` same as JS | unchanged: both are the edition's `code_system.name`, the converter's fallback for a module FHIRsmith's edition table does not know. It belongs with the SNOMED CT names |
| HGVS | `$lookup` | 503, no validation endpoint configured | 500, non-loopback access disabled | `HGVS validator`, version 2.0 | not compared: neither local server can reach a reference service. This server's resource name is `HGVS validator`, which `$lookup` reports when it answers (inferred from the code, not observed) |

Two differences that are not names showed up in the same answers and were not looked into: `$lookup` of `en-US` in BCP 47 with `displayLanguage=fr` has the English display `English (United States)` here and `Anglais (États-Unis)` on JS and tx.fhir.org (`tools/validation_differences.py` already lists BCP 47's English labels); and `138875005` in the UK Edition 20230412 displays as `SNOMED CT Concept (SNOMED RT+CTV3)` here and `SNOMED CT Concept` on JS (tx.fhir.org has no 20230412 UK Edition).

### How FHIRsmith names and numbers provider-backed code systems

A search or read lists a factory as `x-` and its `id()`, with `name()` as `name` (`tx/workers/search.js` `searchCodeSystemProviders`, `read.js`). `$lookup` reports the provider's `lookupName()`, which is `name()` unless the provider overrides it (`tx/cs/cs-api.js`): UCUM's is `Unified Code for Units of Measure (UCUM)` (`cs-ucum.js`), RFC 3986's provider is `Internal URI services` while its factory is `URI services` (`cs-uri.js`). FHIRsmith asks its factories before its loaded CodeSystem resources (`tx/provider.js` `getCodeSystemProvider`), so with `CodeSystem-iso3166-2018.json` loaded beside `internal:country` the factory still answers. A complete CodeSystem supplied with the request goes first (`tx/workers/worker.js` `findCodeSystem`). A search lists every factory as a `not-present` placeholder; a read of a factory that can iterate its codes (`iteratable()`, only US states) adds them.

Each factory class sets its own `id()`: fixed strings (`ndc`, `ucum`, `countries`, `cpt2023`), `loinc` and the version, `RxNorm-` and the version, `SCT-<module>-<date>`, `icd11-<linearization>`. Nothing derives it from the data. This server took the id from the edition's `cs_config` `catalogId` (the ICD-11 editions have it), else a rule per system for LOINC, RxNorm, CPT and SNOMED CT, else `x-edition-` and a digest of `system|version`. The NDC edition had no `catalogId`, so it got the digest.

### Change

- `$lookup` names: UCUM's fact names the system as FHIRsmith's provider does. The BCP 47 placeholder is named `IETF Lang (BCP 47)`, for search, read and `$lookup`. For a code of a system and version a bundled table serves (ISO 3166 2018, M49, ISO 4217, USPS), `$lookup` reports the factory's name, also when a loaded CodeSystem has the same url and version, unless the request supplied a complete CodeSystem for it (`View::factory_lookup_name`).
- `x-us-states` is listed by search as the placeholder; a read still returns the 62 codes (`Body::Factory` keeps both).
- Edition ids, in order: an `id` on the manifest's edition entry, beside `path` and the digests (`{"path": …, "sha256": …, "id": "x-ndc"}`); the edition's `catalogId`; the rule per system; the digest. The entry stays a flat object, so the tools that read `path` from the manifest are unaffected. A manifest `id` that is not a FHIR id stops startup. `config/replay.local.json` gives the NDC edition `x-ndc`, so the installed file is not rebuilt; `tools/convert_ndc_edition.py` writes `catalogId` = `x-ndc` from now on. Documented in [docs/edition-providers.md](../edition-providers.md#edition-resource-ids-task-80) and DEPLOYMENT.md.

Tests: `tests/finite_providers.rs` `lookup_reports_the_provider_name_fhirsmith_reports` (six systems; a loaded USPS CodeSystem; a supplied one) and the search and read assertions added to `bundled_tables_are_listed_and_read_as_code_system_factories`; `tests/edition_names.rs` `edition_id_follows_the_manifest_then_cs_config`; `manifest::tests::edition_entry_may_assign_the_catalog_id_beside_its_path`.

After the change (`names2`/`listall` against `runs/task80/bin-a`, R4 and R5) the only differences from the JS oracle are the NDC version, the SNOMED CT rows and HGVS, and the two displays above. Against `main`, the R4 and R5 listings differ only in the NDC id, the BCP 47 name and the `x-us-states` content.

### Replay and status run

`tools/run_status.sh` ran from the detached worktree `~/hobby/fhirsmith-next-wt-80s` (commit `e731f83`, `state/` linked to the main checkout's, removed afterwards) on `runs/task80/bin-b` (`src` equal to the commit's): `runs/status-80`. [STATUS.md](../../STATUS.md) is regenerated from it. R4 3,473 of 3,534 strict vs JS and 2,858 of 3,479 vs recording; R5 203 of 206 and 166 of 203: the same as `status-79`. This server's replay bodies are identical to `status-79` for all 3,741 R4 and 206 R5 calls (`task77/scripts/bodydiff.py`), and no call changes label: no recorded Publisher call asks for these names or ids. The JS oracle's own bodies differ from its previous run in 24 R4 and 9 R5 calls (among them the CapabilityStatement `date`), which is why the field lists of the `metadata` groups in STATUS.md changed. STATUS.md's official run on the cached ecosystem package: R4 1,745 passed, 43 failed; R5 1,746 passed, 43 failed, no case different from `status-79`.

Gate 268 of 268 (265 and the three new tests), clippy 9. Official suite, runner 7.0.6 tight (`runs/task80/official-final`, against `runs/coord/official-coord79`): R4 1,816 / 36 / 0, R5 1,832 / 36 / 0. No case differs in any field (`runs/task80/diff-final.txt`). The UCUM `$lookup` fixtures accept either name (`$choice:UCUM|Unified Code for Units of Measure (UCUM)$`); no fixture names BCP 47, the geography tables or NDC's id.

Not done: the SNOMED CT rows (owner's decision), the BCP 47 French display and the UK Edition display noted above.

## Task 81

Branch `task/81`, on `main` `2ef210a`. Runs under `../.agent-scratch/fhirsmith-next/runs/task81`.

### SNOMED CT names and ids as FHIRsmith gives them, from the manifest

An edition entry in the manifest can now carry `name` and `lookup_name` beside `id` ([docs/edition-providers.md](../edition-providers.md#edition-names-and-ids-in-the-manifest-task-81)). `name` is the `CodeSystem.name` a search and a read give for the edition, `lookup_name` the `name` `$lookup` reports. Each takes precedence over the `cs_config` key and `code_system.name`, and no edition file changes. The engine has no SNOMED CT rule of its own. This server's names stay the default, and `config/replay.local.json` is unchanged. `tools/fhirsmith_snomed_names.py` writes a copy of a manifest with FHIRsmith's values on each SNOMED CT edition entry ([DEPLOYMENT.md](../../DEPLOYMENT.md#snomed-ct-names-and-ids-as-fhirsmith-gives-them)). The tool holds the module table from FHIRsmith's `tx/sct/editions.js` (main `fac66577`) and follows `SnomedServicesFactory` `name()` and `id()` and `SnomedServices` `getDescription()` in `tx/cs/cs-snomed.js`:

- resource `name`: `SCT <code>`; `SNOMED CT Test Set` for an `xsct` edition; `SCT Unknown Edition` for a module that is not in the table (11010000107, the LOINC extension);
- `$lookup` `name`: `SNOMED CT <edition name>`, or `SNOMED CT Unknown Edition`;
- id: `x-SCT-<module>-<date>`, or `x-xSCT-<module>-<date>` for an `xsct` edition.

For the 22 SNOMED CT editions of the replay manifest, only three values differ from the default: the resource names of all 22, the test edition id (`x-XSCT-…` becomes `x-xSCT-31000003106-20250909`), and the `$lookup` name of 11010000107.

`runs/task80/scripts/listall.py` and `names2.py` ran on this branch's server, on the overlaid manifest and on the default one. The answers were compared with the task 80 answers of the JS oracle (`32e35f4`, same manifest) and of tx.fhir.org R4.

- Overlay against the JS oracle, R4 and R5: every SNOMED CT resource name, `$lookup` name and display agrees, `SCT Unknown Edition` and `SNOMED CT Unknown Edition` for 11010000107 included. One SNOMED CT row still differs: the test edition's id. The JS oracle lists it as `x-SCT-h-t`. Its `sqlite-v2/snomed.js` copies an older `cs-snomed.js` `id()`, which prefixed `x` to the regex match array; FHIRsmith main fixed this in `3db904bb` ("Give each SNOMED CT xsct edition its own id"). tx.fhir.org and main give `x-xSCT-31000003106-20250909`, and so does the overlay. The other differences are those task 80 left: the NDC version, HGVS, and the BCP 47 and UK Edition displays (part B).
- Overlay against tx.fhir.org: every SNOMED CT edition both servers have agrees in id and name, the test edition and `SCT Unknown Edition` included. The remaining rows are editions and versions only one of them has installed.
- Default manifest: the listings (2,050 R4, 1,438 R5) and the 42 lookups are byte-identical to task 80's `list-a`/`n2-a`, with or without part B. With part B, the one difference is the BCP 47 French display.
- R4 replay calls cancer-reporting #23 and ch-vacd #14 are the same request, `CodeSystem?url=http://snomed.info/sct`. With the overlay, our 23 entries differ from the JS oracle's recorded answer (`runs/status-80/js-r4`) only in the test edition's `id` and `fullUrl`. With the JS oracle's `x-SCT-h-t` written into the overlay (`m-overlay-jsid.json`), the bodies are equal once the host is normalised. So under the overlay these two calls match a FHIRsmith main of the JS oracle's vintage, apart from the `id()` fix. They would still differ from the recording, which lists the editions tx.fhir.org had installed then.

Tests: `tests/edition_names.rs` `manifest_names_take_precedence_over_cs_config` (name only, lookup name only, both, over a file with both `cs_config` keys); `manifest::tests::edition_entry_may_assign_the_catalog_id_and_names_beside_its_path`.

### BCP 47 displays in other languages

FHIRsmith's language provider (`tx/cs/cs-lang.js`) gives every tag designations. It lists the English display (`preferredForLanguage`). A tag of only a language and a region also gets the English `Region=`, hyphenated and upper-case forms. Next come the display with each other description of the language, then the language (and region) in French, German, Spanish, Arabic, Chinese, Russian, Japanese and Swahili. The translations come from `tx/data/languages.csv` and `regions.csv` (`library/languages.js` `_loadTranslations`). A missing translation is English, and so is all of Japanese, because the CSV column is `jp`. `$lookup` displays the preferred designation for the requested languages, so `en-US` with `displayLanguage=fr` is `Anglais (États-Unis)`, and `zh-Hant-TW` is `Chinois`. Every designation is a valid display. `$validate-code` of `en-US` with display `Englisch (Vereinigte Staaten)` and no display language is valid, and a wrong display lists all 34 choices, repeats included.

This server already had the same translations (`src/engine/data/bcp47-display.json`), but used them only in `$validate-code` with a display language, and there without the region fallback. Now the BCP 47 fact carries FHIRsmith's designations in its order (`Registries::language_designations`), and the engine's ordinary language selection picks the display in all three operations. Three narrow engine changes make the answers match FHIRsmith's. An expansion keeps the BCP 47 designations' repeats, as it does UCUM's. It leaves out the designation it displays, and in a requested language it keeps the English preferred one. The wrong-display list keeps repeats, as for LOINC. Two general fixes came out of the same probes. The `$lookup` warning "There is no display in the language …" now counts every language of a list (`fr,de` gave the warning although `fr` has a display). `$validate-code` takes a BCP 47 display language list in order of preference (`de;q=0.5,fr` tried German first).

`runs/task81/scripts/bcp47probe.py` asks 93 questions: `$lookup` of ten tags in seven display languages, `$validate-code` of four displays with and without `fr`, and `$expand` with and without designations in three languages. The JS oracle and tx.fhir.org agree on all 93 (`bcp47/js.json`, `bcp47/txfo.json`). On `main` this server differed in 82: it listed no designations and answered in English. On this branch it differs in one. The one is `$lookup` with `Accept-Language: fr`: FHIRsmith answers in English (also for ISO 3166), this server in French. That holds for every code system with translated designations, so it is a separate, general difference and was not changed. `scripts/rawcmp.py` compares the whole bodies of 46 calls: lookups, expansions and validations with no display language and with 13 display-language settings, among them lists with qualities. They are equal apart from three differences that are not displays and predate this task: this server lists `language` and `region` properties in `$lookup`; it puts the fallback warning last where FHIRsmith puts it after `display`; and it echoes `displayLanguage` as given where FHIRsmith reorders it by quality.

Tests: `tests/bcp47_displays.rs` (designation order and count, displays in eight language settings, a script tag, the fallback warning, the expansion's designations in English and French, validation against translations).

### SNOMED CT UK Edition 20230412: `138875005`

This is not one concept. The file `sct-uk-20230412-lo.db` has no language reference set data: 1 row in `designation_acceptability`. The other 21 SNOMED CT files of the replay manifest have 13,175 (test edition) to 3.8 million rows. Its import log shows "decode language refsets: 1 row" from `sct_uk_20230412.cache`, so the FHIRsmith cache it was converted from already lacked them. Every one of its 776,345 active concepts therefore has no preferred term, and the converter stored the FSN as the display (`SNOMED CT Concept (SNOMED RT+CTV3)`, `Myocardial infarction (disorder)`). In the other 21 files, no active concept is displayed by its FSN.

This server gives the stored display in `$lookup`, `$validate-code` and `$expand`. FHIRsmith main's own SNOMED CT provider falls back the same way when a concept has no preferred synonym (`tx/cs/cs-snomed.js` `getDisplayNameEx`: a preferred synonym in any language reference set, then the FSN). The JS oracle's sqlite-v2 provider is not consistent. Its `$expand` gives the stored FSN, the same as this server. Its `$lookup` and `$validate-code` give the first active designation in stored order (`Designations.preferredDesignation` with no preferred one). That is `SNOMED CT Concept` here, but `Airway hyperreactivity` for `195967001` Asthma (`runs/task81/uk`). tx.fhir.org has no 20230412 UK Edition; for its 20261021 UK Edition it displays `SNOMED CT Concept`. No code was changed. The remedy is data: rebuild the UK 20230412 edition from a source that has the UK language reference sets (999001261000000100, 999000691000001104), or replace it with a later UK Edition.

Task 83 replaced the file with UK 20261021, which has the UK language reference sets. Its `138875005` displays as `SNOMED CT Concept` and `195967001` as `Asthma` in this server, on JS and on tx.fhir.org. [UK Edition 20261021](SNOMED-CACHES.md#uk-edition-20261021-task-83)

### Gate, official suite and status run

Gate 271 of 271 (268 and three new tests), clippy 9. Official suite, runner 7.0.6 tight (`runs/task81/official-final`, against `runs/coord/official-coord80`): R4 1,816 / 36 / 0, R5 1,832 / 36 / 0. No case differs in any field (`runs/task81/diff-final.txt`).

`tools/run_status.sh` ran from the detached worktree `~/hobby/fhirsmith-next-wt-81s` (commit `faccf1d`, `state/` linked to the main checkout's, removed afterwards) on `runs/task81/bin-i` (`src` equal to the commit's): `runs/status-81`. [STATUS.md](../../STATUS.md) is regenerated from it. R4 3,473 of 3,534 strict vs JS and 2,858 of 3,479 vs recording; R5 203 of 206 and 166 of 203, the same as `status-80`. This server's replay bodies are identical to `status-80` for all 3,741 R4 and 206 R5 calls (`task77/scripts/bodydiff.py`), and no call changes label: no recorded Publisher call asks for a BCP 47 display in another language or for BCP 47 designations, and the default manifest keeps this server's SNOMED CT names. The JS oracle's own bodies differ from its previous run in 28 R4 and 15 R5 calls, among them the CapabilityStatement `date`. That is why the field lists of the `metadata` groups in STATUS.md changed. STATUS.md's official run on the cached ecosystem package: R4 1,745 passed, 43 failed; R5 1,746 passed, 43 failed, no case different from `status-80`.

Not done: the `Accept-Language` difference in `$lookup` (general, above); the `$lookup` warning's position and the `language`/`region` properties BCP 47 `$lookup` lists (not displays); the UK Edition 20230412 data (needs a new edition file); the NDC version and HGVS rows task 80 left.
