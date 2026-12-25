# Evaluating the server

A change is accepted when it passes the gate. The gate checks code quality, runs the test suite, and compares the server's answers with three references:

- recorded answers of the JS FHIRsmith server;
- recorded answers of an earlier build of this server;
- the official HL7 terminology test suite.

This page describes each stage, the current baseline numbers and where the known differences are explained.

## Where the gate lives

The gate script and its comparison scripts are in [tools/gate/](../tools/gate/README.md). The reference captures it reads are outside the repository.

Generic form:

```sh
[WT=<worktree>] [COLD=1] tools/gate/gate.sh <label>
```

- `WT`: the worktree to check, by default the checkout that contains the script. The script `cd`s into it for every stage, and the replay and official stages run its `tools/` and `config/`.
- `<label>`: names the logs, the copied server binary and the run directories of this gate run.
- `COLD=1`: deletes the package store before the replay and again before the official suite, so each starts from an empty store.

Each heavy stage takes a shared lock file. Only one heavy run uses the machine at a time.

External inputs the script reads (outside the repository; variables and defaults in [tools/gate/README.md](../tools/gate/README.md)):

| Input | Used by |
|---|---|
| Edition files and fixtures directory (`FHIRSMITH_EDITIONS`, `FHIRSMITH_EDITION_DIR=$FHIRSMITH_EDITIONS/fixtures`) | tests, replay, official suite |
| Recorded IG Publisher call corpus and its build list; the replay harness | replay |
| A capture of the same corpus from the JS FHIRsmith server on the same manifest | replay comparison |
| A capture of the corpus from an earlier Rust build | previous-build comparison |
| A copy of the official suite's test directory, and the HL7 Java validator jar | official suite |
| Supplement index directory and package store directory | replay and official suite servers |

## Stages

The script stops at the first failure of fmt or clippy. Test failures are reported, and the later stages still run. The replay and official stages print counts and per-case changes; a person compares them with the baseline below. No threshold in the script fails them.

1. **Format.** `cargo fmt --check`.
2. **Lints.** `cargo clippy --release --all-targets -- -D warnings`. Any warning fails.
3. **Tests.** With the editions directory in `FHIRSMITH_EDITIONS` and `FHIRSMITH_EDITION_DIR=$FHIRSMITH_EDITIONS/fixtures`:
   `cargo test --release --locked --all-targets --no-fail-fast -- --include-ignored`.
   `--include-ignored` runs the tests that need local edition files. The workspace `default-members` include `crates/ecl-compile`, `crates/tx-import` and `crates/tx-fuzz`, so their tests run too. The script prints the passed and failed totals.
4. **Release build.** `cargo build --release --locked`. The binary is copied out and its sha256 printed.
5. **Replay against JS (R4 and R5).** A fresh server starts on `config/replay.t1.local.json`, with paths made absolute and `session_db` set to `:memory:`. The recorded IG Publisher calls are sent serially, in capture order, with `tools/replay_r4_report.py capture <harness> candidate --format transcript --log "<calls>:<builds>" --target <base> --fhir r4|r5 --session client --pace serial --timeout 35 --cache-id-header-only --out <dir>` (a body `cache-id` parameter, which FHIRsmith withdrew, is sent in the `X-Cache-Id` header instead). `tools/gate/replay_cmp.py` then compares each call with the JS capture. Status and body are compared after normalisation:
   - volatile fields `timestamp`, `identifier`, `id`, `meta`, `date`, `lastUpdated` and resource narratives are dropped. Text such as `CodeableConcept.text` and `OperationOutcome.issue.details.text` is compared.
   - Parameters are compared by name, with repeated names kept in order;
   - diagnostics are ignored;
   - uuids, the local port and "in N microseconds" are masked;
   - expansion order and nesting count. Repeated codes with the same system and version are paired in traversal order so that every occurrence is compared. Changes to `expansion.property` declarations are reported as `expansion-property`. Other unclassified expansion and row differences appear as `expansion-fields` and `contains-fields` respectively.

   The script reports calls, equal, differing, and differing by aspect and by operation. The manifest's relative paths resolve against the main checkout's `config/` (`MANIFEST_BASE`), because they point at its untracked `state/` and at files beside it.
6. **Previous Rust build (R4).** The R4 replay responses are compared, call by call, with a stored capture from an earlier Rust build. Expansion identifiers and timestamps, uuids, generated ids and diagnostics timings are ignored. The script prints the number of differing calls.
7. **Official suite (R4 and R5).** A fresh server starts on the tx-terminology/1 test manifest. For each release the gate runs `python3 tools/ecosystem_official.py --url <base>/r4|r5 --validator <validator_cli.jar> --tight --tests <suite tests dir> --out <dir>`. The validator is version 7.0.6. `--tight` runs it as the validator's server mode does; the earlier runner and the non-tight mode drop or fail cases for runner reasons ([history/OFFICIAL-SUITE-FAILURES.md, Task 73](history/OFFICIAL-SUITE-FAILURES.md#task-73)). The suite is HL7 fhir-tx-ecosystem-ig `ec07530` (57 suites, 2,241 published cases; `task270/suite-ec07530`, a `git archive` of `origin/main` in `task243/ig`). The script prints pass/skip/fail counts per release and every test whose result changed against a stored baseline run.

## Baseline

Current `main` as measured by gate `t270b` (branch `task270`) (with `tools/gate/gate.sh` defaults; see [STATUS.md](../STATUS.md#current-references-hand-written-task-222-supersedes-the-oracle-and-suite-named-below) for the per-task log):

| Check | Result |
|---|---|
| fmt, clippy | clean |
| Tests | 1,493 passed, 0 failed |
| Replay vs JS (`task269/replay`, `3d51805a`), R4 | 3,534 calls, 43 differ: 40 `metadata`, 3 `ValueSet/$expand` |
| Replay vs JS (`task269/replay`, `3d51805a`), R5 | 206 calls, 3 differ: 3 `metadata` |
| Replay vs previous Rust build (`task270/baselines/replay-t269m`, main at `t269m`), R4 | 19 of 3,534 differ, each one of the task 270 changes (R4 259, 303, 768, 769, 788, 803, 820, 1360, 1376, 1379, 1919, 1996, 2728, 2729, 2838, 2847, 2924, 3001, 3728; R5 1579 also changed) |
| Official suite (`suite-ec07530`, offline default), R4 | 2,194 pass, 25 skipped by the runner, 8 fail (main `t269m`: 2,168 / 25 / 34) |
| Official suite (`suite-ec07530`, offline default), R5 | 2,211 pass, 8 skipped by the runner, 8 fail (main `t269m`: 2,184 / 8 / 35) |
| Official suite (`suite-20261207`, with `ECOSYSTEM_REGISTRY_URL=https://tx.fhir.org/tx-reg`; an earlier build), R4 / R5 | 2,175 pass / 2 fail (R4), 2,191 pass / 2 fail (R5) — 12/12 `ecosystem/*` pass |

(Official counts are by unique test name as `official_diff.py` counts them; the validator runner counts duplicated names separately.)

A change should leave every count as it is, or explain each call or case that moved.

## Known differences

Replay, R4 43 and R5 3:

- 40 R4 and 3 R5 `metadata` calls: the CapabilityStatement (23 R4, 2 R5) and TerminologyCapabilities (17 R4, 1 R5) describe this server, not the JS server. The JS oracle refresh in [AGENDA.md](../AGENDA.md) row 160 records this as server identity.
- 3 R4 `ValueSet/$expand` calls (511, 787, 2923): each answer is an OperationOutcome. The JS issue has a `diagnostics` string, and this server's has none. [STATUS.md](../STATUS.md#current-references-hand-written-task-222-supersedes-the-oracle-and-suite-named-below) and AGENDA row 160 identify these as JS diagnostics timings.

Official suite (`suite-ec07530`: HL7/fhir-tx-ecosystem-ig `ec07530`, whose expectations follow the upstream `c31df34d` JS changes; on the earlier `e4288d2b` suite 7 R4 and 8 R5 cases expected the answers before those changes, and JS `3d51805a` answers those cases as this server does (`task270/jsprobe`)). Three R5 cases JS `3d51805a` fails and this server passes (`translate/translate-vs-element`, `translate/translate-vs-reverse-target`, `UCUM/expand-ucum-canonical`; JS on R4 passes them): this server is not changed to follow JS there.

Official suite, the same 8 cases on R4 and R5:


- `ecosystem/ecosystem-ee-in`, `-ee-excluded-code`, `-ee-excluded-filter`, `-cc-ch-in-ee-out`, `-cc-ch-out-ee-in`, `-cs-ee-good` (6): the Estonian SNOMED CT edition and answering for code systems held by other ecosystem servers. See [not-implemented.md](not-implemented.md#behaviour-of-txfhirorg-that-the-suite-tests-and-this-server-fails) and the accepted exceptions in [history/OFFICIAL-SUITE-FAILURES.md](history/OFFICIAL-SUITE-FAILURES.md#accepted-exceptions).
- `bugs/cpt-100`: CPT expansion content. The JS server fails the same case on the same CPT file ([not-implemented.md](not-implemented.md#behaviour-of-txfhirorg-that-the-suite-tests-and-this-server-fails)).
- `bugs/sct-ver`: the fixture lists tx.fhir.org's installed SNOMED CT versions; this manifest loads a different set (same section).

These two documents give different causes for the six `ecosystem` cases: the older accepted-exceptions list says the edition is not installed, and not-implemented.md describes the answers' extra parameters. Both describe the same 6 cases.

Runner skips (24 R4, 8 R5) are cases the validator itself excludes for the FHIR version or test mode. The per-suite breakdown is in [STATUS.md](../STATUS.md#official-tx-ecosystem-suite). That table is from an earlier suite version.

## Other checks not in the gate

- `tools/coverage_probe.py`: about 900 sampled requests per manifest against a running JS server ([README](../README.md#compare-with-the-js-server)).
- `crates/tx-fuzz`: differential fuzzing against upstream FHIRsmith ([setup](parity-setup.md), [health checks and replay](../crates/tx-fuzz/README.md)).
- `tools/run_status.sh` and `tools/status_report.py`: the full status run that generates [STATUS.md](../STATUS.md).
- `tools/acceptance.py`: HTTP checks against a running clinical profile.
- Speed claims follow [measurement-rules.md](measurement-rules.md).
- The comparison rules and `--tolerate` flags of `tools/replay_r4_report.py compare` (replay against the recorded tx.fhir.org answers rather than JS) are described in [history/REPLAY.md](history/REPLAY.md). That page's results are from November 2026 builds.

## Not verified

- The baseline numbers are from gate `t270b` recorded in [STATUS.md](../STATUS.md).
- The JS capture's revision: `tools/gate/gate.sh` defaults `JS_CAPTURE` to `task269/replay` (`3d51805a` on `sqlite-v2-format-round2`, checkout `task242/pr489`, upstream `c31df34d` merged, captured on `editions-r4dev-t269`) `PREV_CAPTURE` to `task270/baselines/replay-t269m` and `OFFICIAL_BASE` to `task270/baselines/official-ec07530-t269m` (main's `t269m` binary on `suite-ec07530`).
- The previous-build comparison covers R4 only, against a fixed capture from an earlier build, not the build immediately before the change.
