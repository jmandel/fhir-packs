# Official R4 and R5 terminology ecosystem tests

This run uses the HL7 Java Validator’s `txTests` command, including its R4 request and response converters, response-code checks, whole-resource comparison, expected-value patterns and external diagnostic strings. It is separate from the local semantic projection probe and the Publisher transcript replay. The wrapper selects complete cases from the published suite manifest and supplies original requests, setup resources, expected results and diagnostic overrides to the Validator.

The runs recorded below used a reduced list: at most 39 of the 47 published suites, without translate cases, 1,516 of 1,806 published cases. Not run were `icd-11` (134), `related2` (33), `compare` (28), `omop` (27), `translate` (15), `ecosystem` (12), `closure` (11), `translate2` (10) and 20 translate cases in other suites. The 13 Java runner errors are cases the runner could not execute; they are untested. The wrapper now runs the full manifest by default and prints any exclusion. Full-manifest results per suite are in [STATUS.md](../../STATUS.md).

## Correctness handoff release

The 39-suite run on `d30e6701` passed 1,475 of 1,516 listed cases on R4 and 1,476 on R5. Comparison failures were 26 on R4 and 25 on R5, with 13 Java runner errors and two skips per endpoint. The only changed exchange among the 1,572 compared per release was the now-passing R5 canonical-mass expansion. Both Publisher replays preserved every normalized body and verdict. Separate real-data and wire probes cover the URI and SNOMED cases the official suite missed. [Integrated run](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/compare.log) · [Handoff resolutions](CORRECTNESS-HANDOFF.md)

The final handoff executable `dc8b0b34` retained these outcomes after binding the clinical filter inventory to the STU3 source, correcting nested stored imports and caching unrestricted fallback searches. Relative to the intermediate release, the canonical mass members now follow STU3 source order on both releases. Every projected row still matched by identity. Publisher outcomes and normalized bodies were unchanged. All 137 Rust tests and 18 expansion wire tests passed. [Final regression comparison](../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-verified/compare.log)

## Procedural inventory release

The 39-suite run on `bfa5c259` passed 1,475 of 1,516 listed cases on each endpoint. Each had 26 comparison failures, 13 Java runner errors and two skips. The sole changed case outcome was `tx.fhir.org/hgvs-expand-all`, now passing on both releases. [Final run and raw exchanges](../../../.agent-scratch/fhirsmith-next/runs/procedural-qa-final) · [Provider coverage](../edition-providers.md#internal-provider-inventory)

## Earlier cross-release baseline

The official Java runner executed the same 39 suites on the optimized binary `8ba699b193fc277834974e4e1dafec0660fc0e8584f3b595b4e36b9c03e6149c`. The two invocations used the release-specific catalogs in the replay manifest and identical clinical defaults. The runner negotiated FHIR 4.0 and 5.0 through `$versions`. Both selected six modes and returned exit status 1. [Final manifests, Java reports and per-occurrence transitions](../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-01)

| Release | Listed | Passed | Comparison failures | Runner errors | Skipped |
| --- | ---: | ---: | ---: | ---: | ---: |
| R4 | 1,516 | 1,474 | 27 | 13 | 2 |
| R5 | 1,516 | 1,474 | 27 | 13 | 2 |

R4 reproduced every Q17 case result, including duplicate-name occurrences. The intervening dual-release build had lost `UCUM/validate-ucum-all-bad`; it passes again. R5 gained 94 comparisons from its first 39-suite run with no lost passes. Those gains comprise all 92 remaining version-suite failures, the UCUM experimental warning and the VSAC detailed-race validation. Each release now passes all 208 version-suite comparisons.

Changing only the default International SNOMED edition from 20250201 to the named fixture's 20260701 converted 22 failed comparisons to passes on each release. This left five failures on each release in the focused tx.fhir.org, bugs and UCUM runs. Both retain the missing HGVS provider, a different SNOMED version inventory and two CPT comparisons. The 100-code CPT page agrees with the first 100 licensed source rows; the fixture selects different members starting at index 96. The raw 1,000-code CPT page includes the warning and its contained-outcome reference on both endpoints. Java removes the reference during comparison. R4's fifth failure is the VSAC inclusion's explicit CDCREC 1.2 constraint. R5 passes that fixture using its separately sourced VSAC binding, but the R5 common-unit package supplies 38 canonical mass members to both Rust and pinned FHIRsmith where the fixture expects 68. The 13 runner errors on each release occur in the same published `200|4xx` alternative-response fixtures. [R5 case-by-case causes and diagnostic hashes](../../benchmarks/r5-official-cases.json) · [Aligned R5 clinical profile](../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-01/named-r5)

A loopback recorder captured 1,572 completed Java HTTP exchanges for each release. In the native property example the Java request posts Parameters to `/r5/ValueSet/$expand` with media parameter `fhirVersion=5.0`. The server response carries the same version, native `expansion.property` declarations and typed `contains.property` values. The recordings also include metadata, cache/setup traffic, searches, both validation operations and ordered nested batch responses. The complete exchanges are disk-local because some fixtures use licensed terminology. [R5 native property exchange](../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-01/r5-native-property-exchange.json) · [R5 batch exchange](../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-01/r5-batch-exchange.json) · [Recorder](../../tools/record_official_wire.py)

## Reproduce the run

Start a release build with [the replay manifest](../../config/replay.t1.local.json) following [the startup commands](../../DEPLOYMENT.md). For a clean local checkout, generate the M49 CodeSystem as shown in the startup guide. Run the official comparator with Java 17 and the validator CLI JAR, version 7.0.6 in tight mode: `--tight` compares as the validator's server mode and FHIRsmith's CI do, without the command line's removal of `expansion-issue` ([Task 73](OFFICIAL-SUITE-FAILURES.md#task-73)). The two invocations use the same default suite selection, including `big`. The second activates only general mode.

```sh
validator=../.agent-scratch/fhirsmith-next/validator/7.0.6/validator_cli.jar
python3 tools/ecosystem_official.py --validator "$validator" --tight \
  --out ../.agent-scratch/fhirsmith-next/runs/fhirsmith-next-ecosystem-combined
python3 tools/ecosystem_official.py --validator "$validator" --tight --general-only \
  --out ../.agent-scratch/fhirsmith-next/runs/fhirsmith-next-ecosystem-general
```

The wrapper defaults to the maintained local `hl7.fhir.uv.tx-ecosystem#current` test package. Use `--tests` to point to another extracted package’s `tests` directory. The wrapper retains the official `report.json`, `test-results.json`, converted R4 wire resources, available expected and actual resources, and `runner.log`. It adds `scoped-summary.json` with skip reasons, `invocation.json` with requested and log-confirmed modes and Java exit status, and `paging-fixtures.json` with the expected response variant and an independent comparison of unsorted flat page identities. A nonzero exit code indicates official comparison failures. For loopback HTTP the wrapper supplies temporary validator settings so the CLI can negotiate the local endpoint. Use the maintained fixtures for that run.

The recorded test run (the counts above) used Validator **7.0.5** (Git `17db3661806b`, JAR SHA-256 `9dfe9f305b0f9389eceade2a4a1c9a2740d7b0e614066fdf07a78b571c76d92f`) and tests **1.9.3** from the 2026-11-17 build of `#current`. The suite manifest SHA-256 is `d6b88868c9cf0bcd1c9b62c79f5f4edd83228c7d193d523005580a7595d7975b`. The package’s `messages-tx.fhir.org.json` supplies expected server-specific messages and has SHA-256 `1140e6e70a0792018e067bd7140f8c6d597483708c1cd244b787fdea8cb5c83a`. The CLI independently detects the server’s FHIR version. Runs since task 73 use Validator **7.0.6** (Git `86bf796ddc97`, JAR SHA-256 `2686590539f0b3ba7683149b25d78249f6886c04e2c326e884c5049d8947df89`) in tight mode, with 50 suites and 1,887 published cases; the current result and the accepted exceptions are in [docs/history/OFFICIAL-SUITE-FAILURES.md](OFFICIAL-SUITE-FAILURES.md).

The documented wide-profile command reached `/r4/metadata`, reporting FHIR `4.0.1`. A second process with fresh session and supplemental index directories created its SQLite session store and a 13,586,432-byte installed-supplement index before completing startup. The pinned media-type registry now resolves through a verified byte-identical copy in the local `chaos-data` store.

## Integrated follow-up

Q9 passed **1,474 of 1,514 executed**, with 27 comparison differences and 13 runner errors. Q8 gained both CPT unbounded/count-only cases and NDC validation. Q9 also passed metadata after declaring the tested ecosystem version and support for CodeSystem inputs. Two cases were skipped. With the named profile selecting International 20260701, the tx.fhir.org and bugs suites together passed 41 of 46. The five remaining fixtures exercise HGVS availability, two CPT comparisons, CDCREC release choice and the installed SNOMED inventory. [Run register](workplan/WORKPLAN.md)

Q7 passed 1,470 of 1,514 executed across 39 suites. Matching each named case and duplicate occurrence against Q6 gave 72 new passes and zero lost passes. The remaining comparisons are metadata (1), tx.fhir.org (18) and bugs (12). Another 13 cases encountered Java runner errors and two were skipped. The separate HTTP acceptance suite passed on the same binary, including mixed pages, deep offsets, session reuse and localized supplement filters. [Run register](workplan/WORKPLAN.md)

Of the named tx.fhir.org failures, 17 SNOMED cases pass when the server selects the fixture’s International 20260701 edition. Together with the already passing SNOMED case this gives 18/18 on that edition. The historical replay profile selects 20250201 by default. The remaining named failure asks to expand the entire HGVS code system.

The R3 combined run passed 253 of 257 executed cases after enabling CodeSystem subsumption. Three Java 7.0.5 cases failed before dispatch. The fourth failure concerns the CapabilityStatement fixture, which now reports a missing extension. The fixture also expects conformance to the full R4 terminology-server CapabilityStatement, including ConceptMap operations beyond the implemented endpoints. The counts below preserve the earlier run and its scope. [Run register](workplan/WORKPLAN.md)

The same 39-suite workload improved from 773 to 1,098 passes out of 1,514 executed cases. Matching test names and duplicate occurrences identified 331 new passes and six former passes lost in overload validation. The second run also recorded 403 comparison failures, 13 runner errors and two skipped cases. The next combined run passed 1,113 of 1,514, recovering every overload regression. It gained 15 passes and lost zero. Version passed 208/208, both language suites passed 52/52 and parameters passed 35/35. The [workplan](workplan/WORKPLAN.md) tracks the overload regressions and the [validation report](VALIDATION-PARITY.md) records the focused controls.

Reproduce both broad runs' suite selection with the pinned fixtures above and a fresh output directory.

```sh
python3 tools/ecosystem_official.py --validator "$validator" --out ../.agent-scratch/fhirsmith-next/runs/fhirsmith-wide-new \
  --suites metadata properties simple-cases parameters language language2 global-lang-pack extension-codes \
    extension-codes-3166 extensions validation version overload fragment big other \
    errors deprecated notSelectable inactive case tho exclude search \
    default-valueset-version tx.fhir.org loinc snomed sct-ec sct-ecl batch UCUM \
    mimetypes bugs permutations regex-bad langcodes icf icf-ec
```

To check the named server fixtures using the same installed catalog and the International release assumed by their expected responses, run the following from the checkout. The runner resolves the current manifest, saves its effective copy, records the executable digest and uses a new output directory. Local official runs selecting either named suite default to July 2026. Use an explicit February release override to exercise the historical default.

```sh
FHIRSMITH_SCT_DEFAULT=http://snomed.info/sct/900000000000207008/version/20260701 \
  bash tools/run_release_replay.sh intl-reference-local official tx.fhir.org bugs
```

The local clinical launcher applies two named CPT fixture tolerances when running the bugs suite. Both compare every returned code and display against the installed 2023 SQLite catalog. `native-cpt-order` selects rows in source order, and `uncapped-cpt-page` expects all 1,100 requested rows without a publisher-limit warning. The remaining fixture metadata stays under the Java comparator. Each run records its tags in `invocation.json`. Set `FHIRSMITH_OFFICIAL_PROFILE=published` to run the original fixtures. Direct invocations of `ecosystem_official.py` use the original fixtures unless passed `--native-cpt-catalog PATH`. See the [upstream issue log](UPSTREAM-ISSUES.md).

## Earlier baseline

Both invocations targeted the same release binary on loopback and detected R4 through `$versions`. The binary SHA-256 was `722e8a107f3791fdff7668627641a5fc565b696f3eba562976531804eb0eb6c8`. Counts below come from the official Java reports. Both Java invocations exited with status 1.

| Invocation | Modes confirmed in `runner.log` | Executed | Pass | Comparison failure | Runner error | Skip |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| General-only | `general` | 63 | 59 | 1 | 3 | 195 |
| Combined | `general`, `icf`, `mimetypes`, `tx.fhir.org` | 199 | 195 | 1 | 3 | 59 |

| Suite | General pass / executed | Combined pass / executed |
| --- | ---: | ---: |
| `metadata` | 1 / 2 | 1 / 2 |
| `properties` | 2 / 2 | 2 / 2 |
| `simple-cases` | 28 / 31 | 31 / 34 |
| `global-lang-pack` | 18 / 18 | 19 / 19 |
| `batch` | 5 / 5 | 5 / 5 |
| `big` | 5 / 5 | 5 / 5 |
| `UCUM` | 0 / 0 | 9 / 9 |
| `mimetypes` | 0 / 0 | 22 / 22 |
| `langcodes` | 0 / 0 | 31 / 31 |
| `icf` | 0 / 0 | 70 / 70 |

The combined run skips 58 subsumption cases and one R5-only UCUM case. The general-only run skips the same 58 subsumption cases, 133 cases from inactive provider suites, and four cases that individually require `tx.fhir.org`. The three runner errors in both runs are null-string exceptions in `simple-expand-enum-bad`, `simple-expand-enum-invalid`, and `simple-expand-isa-invalid`.

The single response mismatch in this earlier run was the CapabilityStatement fixture. At that point the server lacked the required CodeSystem `$subsumes` operation. All dispatched expansion, lookup and validation cases in this selection passed, including all five batch cases. The three runner errors occur before the Java client sends a request when choosing between the published HTTP 200 and 4xx responses. In a separate diagnostic invocation each original request passed its published 4xx fixture. The diagnostic run does not alter the official counts.

```sh
python3 tools/ecosystem_official.py --validator "$validator" --general-only \
  --suites simple-cases --published-4xx-only --out ../.agent-scratch/fhirsmith-next/runs/fhirsmith-next-published-4xx
```

### Paging evidence

TxTester 7.0.5 and 7.0.6 sort expansion entries by code at each level after the server chooses the page. A precise fixture can check which members were returned. Its passing result gives no guarantee about their original HTTP order. The independent diagnostic in `paging-fixtures.json` keeps the original R4 conversion trace order and compares literal flat `(system, code)` identities against the fixture. It preserves duplicate occurrences. Version and display behavior remain in the official result and the separate native acceptance tests. [TxTester comparison](https://github.com/hapifhir/org.hl7.fhir.core/blob/17db3661806b/org.hl7.fhir.validation/src/main/java/org/hl7/fhir/validation/special/TxTester.java#L1606-L1623) (7.0.6: [lines 1630-1647](https://github.com/hapifhir/org.hl7.fhir.core/blob/86bf796ddc97/org.hl7.fhir.validation/src/main/java/org/hl7/fhir/validation/special/TxTester.java#L1630-L1647)) · [Expansion sorting](https://github.com/hapifhir/org.hl7.fhir.core/blob/17db3661806b/org.hl7.fhir.validation/src/main/java/org/hl7/fhir/validation/special/TxTesterSorters.java#L114-L135) (`TxTesterSorters.java` is the same file in 7.0.6)

| Cases | General-only result | Combined-variant result |
| --- | --- | --- |
| `big-echo-zero-fifty-limit`, `big-echo-fifty-fifty-limit` | Both pass the default `*-valueset.json` fixtures, which use `$count-arrays$` for `contains`. Each page has 50 rows. | Both pass the precise `*-valueset-precise.json` fixtures selected by `response:tx.fhir.org`. Each has the expected identity multiset. Both raw sequences differ from the fixture sequence. |
| `simple-expand-isa-o2`, `simple-expand-isa-c2`, `simple-expand-isa-o2c2` | Skipped because all three require `tx.fhir.org`. | All pass their literal expected fixtures. Their raw ordered identities also match those fixtures. |
| `simple-expand-contained` | Passes its default response fixture, including the explicit one-row page. | Same default fixture and same result. |
| `expand-lang-language`, `expand-lang-both` | Provider suite is inactive. | Both pass their default fixtures, including expansion extensions and totals. Each five-row page has the expected identity multiset. The first matches fixture order, and the second differs. |

All five `big` cases pass, including cycle diagnostics. Independent native HTTP checks cover deep numeric offsets and unsorted page boundaries. [Native HTTP checks](../../tools/acceptance.py)

## Published alternative outcomes

Q8 retains 1,473 passes, 28 comparison failures, 13 runner errors and two skips. All 13 runner errors occur in published `200|4xx` expansion fixtures. Their original Java entries are errors and have no matching converted R4 request or response. The first three log a stack trace through `TxTestData.loadFile` during fixture loading. Java suppresses the repeated stack in the other ten. Replacing the ambiguous selector with either published branch let all 13 dispatch. The diagnostic found no other runner error in Q8.

The separate branch runs preserved the Q8 modes, setup and fixtures. Eight requests returned 422 and passed the official comparison for their published 4xx outcome. The other five returned partial 200 expansions. All five returned the expected total, code/display membership, and warnings linked by the R4 `expansion-issue` extension. Java's comparison reported the extension missing even though it was present in its converted R4 response. Four of the five matched the fixture's ordered rows. The remaining LOINC enumeration returned `LL2972-9` before `2339-0`, the reverse of the fixture. The diagnostic records membership and order separately and leaves all original results unchanged.

Run the optional diagnostic against the same release and manifest as the source run. Give it a fresh output directory.

```sh
python3 tools/ecosystem_alternatives.py \
  --validator "$validator" --url http://127.0.0.1:19730/r4 \
  --official ../.agent-scratch/fhirsmith-next/runs/disk-wide-03 \
  --out ../.agent-scratch/fhirsmith-next/runs/q8-alternatives-new
```

It saves the two branch manifests and Java reports, the original errors, and field comparisons from available R4 conversions in `diagnostics.json`. The field audit checks total, membership and order, warning severity and code, terminology coding, message IDs, and references to contained outcomes. Java remains responsible for whole-resource comparison and external diagnostic prose. Errors that cannot be linked unambiguously to a published alternative fixture remain in `other_runner_errors`. The Q8 diagnostic evidence is in `../.agent-scratch/fhirsmith-next/runs/q8-alternatives`.

## Procedural providers across R4 and R5

Run the HTTP control against both endpoints of the same replay profile.

```sh
python3 tools/check_procedural.py \
  --r4 http://127.0.0.1:19730/r4 --r5 http://127.0.0.1:19730/r5 \
  --out ../.agent-scratch/fhirsmith-next/runs/procedural-cross-release-new
```

It checks UCUM, BCP 47, MIME, RFC 3986 and ICF lookup and validation, including malformed expressions, a variant prefix mismatch, normalization and ICF qualification. It compares every entry in both batch operations with an independent single call. It asks for an interior page before fetching the complete seven-member expansion and then compares overlapping, count-only, last and past-end pages. The mixed expansion includes LOINC 2.83 and International SNOMED 20250201. R4 property extensions and native R5 properties reproduce the same ordered codes, displays and typed values.

The augmented official run passed 185 R4 comparisons and 184 R5 comparisons with one skip on each release. One R5 UCUM comparison still expects 68 rows. R4 and R5 core supply different versions of the common-unit ValueSet, with 1,364 and 848 listed entries respectively. On the installed R5 package, Rust and the pinned worker return the same 38 ordered canonical-mass rows and the same expansion metadata after excluding the generated identifier and timestamp. The R5 rows include `/100.g` and `ag`, and the fixture contains 32 other rows from the older selection. The leading solidus now applies to the immediately following component. The grammar fallback also reports the R5 common-unit ValueSet's experimental status. [UCUM syntax rules](https://ucum.org/ucum)

Disk-backed requests, responses and the official reports are under `../.agent-scratch/fhirsmith-next/runs/procedural-mixed`.

## Direct R5 controls for the 13 Java runner errors

The wide R5 Java run reports 13 pre-dispatch errors in fixtures with a published `200|4xx` alternative. The direct control posts each original R5 Parameters request with its published suite setup to the R5 endpoint, in isolation from the Java runs and without a client session. It selects the fixture branch by the observed HTTP status and compares the published R5 fields directly.

Eight requests returned 422. Their OperationOutcome resource types, issue severities, issue codes, terminology details and message IDs all matched the selected 4xx fixtures. Five returned partial 200 expansions. All five matched totals, code/display membership and the contained warning fields linked by the expansion-issue extension, with every reference resolved. Four matched the published order. LOINC `loinc-expand-enum-bad` returned `LL2972-9` before `2339-0`, the reverse of the fixture. The check retains that ordering difference. The 13 results are separate diagnostic evidence. The wide Java comparisons still record 13 runner errors.

```sh
python3 tools/ecosystem_alternatives.py --direct-r5 \
  --url http://127.0.0.1:19730/r5 \
  --official ../.agent-scratch/fhirsmith-next/runs/cross-release-official-01/r5 \
  --out ../.agent-scratch/fhirsmith-next/runs/alternatives-r5-new
```

The control retains the native requests and wire responses alongside `direct-r5.json`. It compares selected fields and leaves the published message templates and Java whole-resource results intact. The recorded controls used optimized binary SHA-256 `8ba699b193fc277834974e4e1dafec0660fc0e8584f3b595b4e36b9c03e6149c`. [Direct artifact and field comparison](../../../.agent-scratch/fhirsmith-next/runs/alternatives-r5/results/direct-r5.json)

### Java-free R5 alternative-response checks

The direct runner can select the 13 published alternative-response tests from the fixture manifest and call the endpoint without a JVM or a previous official report. Supply a fresh output directory. The default selection covers simple-cases, overload, LOINC and SNOMED in their named modes.

```sh
python3 tools/ecosystem_alternatives.py --direct-r5 \
  --url http://127.0.0.1:19730/r5 \
  --out ../.agent-scratch/fhirsmith-next/runs/native-r5-alternatives
```

The runner selects the expected fixture using the actual HTTP status, retains requests and raw responses, and exits nonzero for a failed selected-field check. It verifies issue severity, issue type and message IDs, linked contained outcomes, totals, declaration arrays and complete expansion rows with multiplicity. Top-level sibling order is reported separately. Message-template text and whole-response conformance still need independent checks. This result covers the alternative-response fixtures; the 39-suite Java score remains a separate measure.

On 18 November 2026 UTC, all 13 passed these checks on both the frozen local R5 release and live tx-dev. Local returned eight 422 responses and five partial expansions. Tx-dev returned thirteen partial expansions. Both branches are published for each case. The local HTTP check took approximately 0.15 seconds after startup. [Live direct report](../../../.agent-scratch/fhirsmith-next/runs/java-free-r5-TyB96znV/direct-r5.json) · [Frozen local exchanges](../../../.agent-scratch/fhirsmith-next/runs/alternatives-r5/results)
