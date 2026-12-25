# Handoff: FHIRsmith coordination and fhirsmith-next

## Takeover review, 2026-11-19 evening

The original coordinating session took the work back and re-verified `main` `4748b53`. Tests, the R4 replay (labels identical to `agenda-diffs-l1`) and the official suite show no regression, and a code review found no wrong answer. The performance claims in the sections below are narrower than they read: no FHIRsmith column since 11-18, one unchecked pass per family on differing catalogs, text-search timings over different pages, and a local EX07 loss on the generated pool (Rust 251-319 ms, TermBox 191-210 ms). Treat them as provisional until AGENDA tasks 56-61 are done. Stale below: test counts (now 166 / 0 / 45 without data, 211 with), "Task 47 not started", the PR table in section 4. [Reports](../../../.agent-scratch/fhirsmith-next/runs/takeover-review/) · [Tasks 56-61](../../AGENDA.md#task-list)

## Same-host TermBox comparison, 2026-11-19

The local 50-client run covered all 20 published families on the same three physical cores and NVMe. Each complete stack ran alone with access to the 62.7 GiB, swap-free host. Rust had lower raw p95 in all 20 families. Six mixtures had published assertion failures on one or both servers. Among 16 families with matching positive result fields, Rust had the lower p95 in both rounds for 15. The catalog search rounds split. The scorecard also reports same-input comparisons, positive catalog and current NLM controls, and the limits of supplement support on this TermBox build. Use the equal-resource tables for local targets. The separate usual-deployment data retains the 20 GiB TermBox application cap. [Results and resource settings](../../benchmarks/local-termbox-round0.md) · [Plan](../../AGENDA.md#one-search-index)

## Shared concept names landed, 2026-11-19

Local main merged `experiment/shared-concept-names` at `6f3fcef`. It fixes the previously open listed RxNorm defect. A single concept-name builder covers RxNorm explicit lists, generic package CodeSystems and both configured and private supplements. The scope, HTTP correctness checks, 20-family screen, Publisher replay, clinical picker, and startup costs are recorded in the results. The two remaining published p95 gaps in this screen are EX04 and EX07. [Measured outcomes](../../benchmarks/shared-concept-names.md) · [Current plan](../../AGENDA.md#one-search-index)

## Earlier designation index decision, 2026-11-19

The combined SQL and Rust filter probe found identical candidate IDs on 128 SNOMED inputs. The small differences in candidate p95 leave the executor choice open. Keep the concept-ID selection boundary. Configured, request-only and client-session translations have an HTTP regression control using the real Uzbek LOINC supplement. This motivated the shared-name experiment now recorded above. [Design closeout](../../AGENDA.md#one-search-index) · [Measured join comparison](../../benchmarks/designation-search-trial.md#where-to-combine-text-and-structural-filters)

Local main landed the source-aware list paging change from `f29df71`. At that point an explicit RxNorm name match remained open. The complete fix (`65fcccf`) passed both FHIRsmith references and regressed published EX04 p95 in two alternating trials. [Production change and remaining defect](../../benchmarks/designation-search-trial.md#production-change-and-remaining-defect)

The shared positional FTS5 implementation is preserved on the local branch `architecture/designation-search`. Whole-system SNOMED search and combined text and relationship queries regressed. Direct reads of selected names fixed the trial’s 50-code LOINC outlier. The overall replacement added source-index lifecycle and runtime code. Keep production on its existing search architecture. The comparison uses 85 current NLM definitions. [Performance, answer comparisons and decision](../../benchmarks/designation-search-trial.md) · [Overall plan](../../AGENDA.md#one-search-index)

## Earlier architecture candidate and VSAC inputs, 2026-11-19

New experiments use NLM API definitions through the existing standalone adapter. Two active interactive cases now use CommonLOINCLabCodes `20260403` (18,562 LOINC codes at the November 19 API read). The pinned agent case and the unversioned backend case passed on the Rust server with the API-generated package installed. For implementation, start with the package writer: package CodeSystems currently use in-memory indexes, while the candidate shares one designation-level FTS5 representation across package, native and private sources. [Candidate and evidence](../../AGENDA.md#one-search-index) · [Current workload setup](../../benchmarks/workloads/interactive-workflows.md#reproduce)

## Interactive EHR, agent and backend baseline, 2026-11-19

For performance, start with the [same-input timing table](../../benchmarks/workloads/interactive-baseline.md#performance-on-the-same-inputs). EHR lookup and validation p95 favored Rust in all three rounds. Final-edit p95 favored local TermBox in two. The first-letter example in that table gives the time to visible suggestions.

Current Rust completed 48/51 source-checked workflows and local TermBox completed 18/51. For EHR search alone, their intended codes appeared on 23/25 and 22/25 final pages, respectively. Local TermBox sometimes returned a different active primary code during validation. Rust's main gaps were first-character feedback, two active SNOMED synonyms and variable mixed-load picker p95. The earlier Rust control had the same workflow outcomes. The three exploratory string searches have separate scores.

Task 54 is complete. Task 55 joins the interactive evidence to the proposed positional FTS5 comparison in task 53 and adds a mixed-load tail experiment. The Publisher and Round 0 results remain available independently. [Current experiments and decision criteria in the overall plan](../../AGENDA.md#current-be-experiments) · [Interactive results and adjudications](../../benchmarks/workloads/interactive-baseline.md) · [Fixtures and reproduction](../../benchmarks/workloads/interactive-workflows.md)

## Selection promotion, 2026-11-19

Local main now contains the selection operators and the ValueSet content repair via `615c116`; the verified source is `133fbd2`. The portable FTS5 operator experiment is included via `08820d0`. Nothing was pushed. Read the [promotion scorecard](../../benchmarks/selection-promotion.md) for all 20 same-machine and historical TermBox comparisons and the [search-scope note](../../benchmarks/selection-search-scope.md) for exactly which operators and workloads were exercised. The [per-case answer table](../../benchmarks/selection-answers.md) includes differences between engines.

The corrected release passed all 205 Rust tests and 168 mixed-workload source checks. The independent all-wire replay found 768 intentional catalog changes, zero unexpected differences. Official conformance retains 269 failures per release. The same-answer generated EX07 gap and validation of inline Publisher resources remain the clearest performance follow-ups. A positional FTS5 design for richer query syntax remains an open architecture question. Tasks 47, 48, 50 and 52 are complete; see tasks 51 and 53 in [AGENDA.md](../../AGENDA.md). Older status entries below describe earlier snapshots.

## Current local branches, 2026-11-18

- `agenda/integration` is at `d9f7a20`. It includes the formerly pending `agenda/perf` branch
  (`2b42b38`, merge `282c4df`) and the independent RxNorm expansion status fix `66321ec`.
- On the published EX04 pool, integrated Rust reached 568.5–581.4 ms p95 at 50 clients with answer
  caches off. The published TermBox target is 422.7 ms. On the generated pool Rust reached
  75.1–78.6 ms. All 50,776 timed answers passed their checked expectations.
- `agenda/selection` is a separate B+E prototype. Its final code is `c9ca408` and its documented tip is
  `6451782`. See [the experiment report](../../../fhirsmith-next-wt-selection/benchmarks/selection/README.md).
- The fixed Rust responses for the three changed generated EX04 queries (850, 1193 and 1388) match both
  FHIRsmith controls on all 12 page/count/active-only checks, including complete row objects. Of the 3,948
  recorded IG calls, zero exercise expansion text search. The next decisions for search and for IG tail
  latency are in [AGENDA.md](../../AGENDA.md) under tasks 45, 48–50 and the B+E evidence table.
- New evidence lives in `../.agent-scratch/fhirsmith-next/runs/{agenda-perf-finish,agenda-selection-design,agenda-selection-controls}`.
  Earlier branch snapshots below give the history leading to these commits.

Written 2026-11-18 22:00 CST (2026-11-19 04:00Z) because the coordinating session ran out of credit. It covers
both lines of work the session was coordinating. Section 2 ("State of the two workers at stop") is filled in last;
if it says "not reported", read the worker reports named there.

Read with: `AGENDA.md` (this repo, main: task list, tables, log), `~/hobby/fhirsmith-sqlite-next/TRACKER.md` (upstream
PR log; newest lines at the bottom), `~/hobby/fhirsmith-sqlite-next/OVERVIEW.md` (map of the JS-side work).

## 0a. Update 2026-11-19 00:05 CST: Grahame merged six PRs and asked for changes on three

Supersedes the PR table in section 4. Upstream main is `ea00142a`. Merged: #407, #408, #409, #412, #413, #415. Still
open: #405 (draft), #410, #414, #416, all mergeable and clean. Grahame's requests, verbatim in the PR threads and
summarised in the last TRACKER.md line; **none started, no replies posted**:
- **#410** (valid-versions message): a paired PR on HL7/fhir-tx-ecosystem-ig on a branch named
  `fix/valid-versions-message` with suite tests mirroring the jest test (`$external$` for message text,
  `"http-code" : "4xx"`), plus a warning, not a failure, when a request uses a supplement that carries the URL of
  the code system it supplements; the suite tests expect the warning.
- **#414** (`profile`): refuse everything that is not an inline Parameters resource with a 4xx (ExpansionProfile,
  other resource types, uri/canonical/string values), on the R3 endpoint too; extend the test with a `valueUri`
  profile and a non-Parameters resource.
- **#416** (text filter 422): give the Issue a message id (also added to core's `Messages.properties`), a translated
  message and a tx-issue-type code, as the default `filter()` beside it has.
- **#416, added 00:35 CST:** Grahame's `8277a6db` gave currencies, countries, area codes and US states a text
  search on main. The 500 remains for providers that still inherit the default (HGVS, URI, mime types, language,
  CPT, OMOP), but #416's test and PR-body repro use currencies, which now answer 200. Update the branch from main
  and move the test and repro to one of the remaining providers, together with the requested message id work.

These are promised review changes: standing approval lets the coordinator push them after review, and each needs a
draft reply for Josh. Rust follow-ups: fhirsmith-next should match the new `profile` refusal and the supplement
warning once they land. The issues register doc needs the six merges added.

## 1. What a new session must do first

1. **Recreate the PR watch.** It was a session-only cron (every 2 h at :23) and died with the session. One log line
   per check in TRACKER.md; message Josh only on a change. Watch HealthIntersections/FHIRsmith #405, #407, #408, #409,
   #410, #412, #413, #414, #415, #416.
2. **Check the two worker worktrees** (`-wt-perf`, `-wt-diffs`): see section 2. Review before merging into
   `agenda/integration`; nothing there has been reviewed by the coordinator.
3. **Check #408-#410 and #412-#416 Test results.** At about 21:40 CST all were mergeable with Code Quality, merge-audit,
   Security Scan and Dependency Analysis green and Test still running (the branches had just been updated from main
   `b98a7bf5`). #405 and #407 were fully green. No comments or reviews on any of them.

## 1a. How this work is run

**Roles.** One coordinating session (Claude Code, working directory `~/hobby/fhirsmith-next`) does no feature work
itself. It writes briefs, starts subagents, reviews what they hand back, merges, keeps the tracking files current,
talks to Josh, and is the only one that pushes or opens PRs. Subagents do the work and commit locally.

**One worker, one worktree, one branch.** Each worker gets its own git worktree beside the repo, named
`~/hobby/fhirsmith-next-wt-<name>` on branch `agenda/<name>`, created from the current `agenda/integration` head
(`git -C ~/hobby/fhirsmith-next worktree add ../fhirsmith-next-wt-<name> -b agenda/<name> agenda/integration`).
Workers never touch another worktree or `main`. Worktrees present now (`git worktree list`): `integration`
(merge target), `fixes`, `perf`, `diffs`, `status`, `measure`, `querycost`; the last three are finished and merged
and can be removed. Upstream FHIRsmith fixes use the same pattern under
`~/hobby/.agent-scratch/upstream-1118b/<branch-name>/`, one worktree per PR branch off upstream main.

**Where things are written down.**

| File | Holds | Who writes |
|---|---|---|
| `~/hobby/fhirsmith-next/AGENDA.md` (branch `main`) | Rust-side plan: worktree table, scoreboard, progress on answer differences, performance tables vs FHIRsmith, open questions for Josh, numbered task list, dated log (newest at the bottom), decisions | coordinator only; commit on main after every hand-back or decision |
| `STATUS.md`, `docs/not-implemented.md`, `docs/measurement-rules.md` (on `agenda/integration`) | The scoreboard with fixed denominators, the not-implemented list, the timing rules | workers, via merges |
| `~/hobby/fhirsmith-sqlite-next/TRACKER.md` | Upstream FHIRsmith: every PR, one line per PR-watch check, open threads; newest at the bottom | coordinator |
| `~/hobby/fhirsmith-sqlite-next/OVERVIEW.md` | Map of the JS-side work: branches, tests, demo, tools | coordinator, rarely |
| `~/hobby/.agent-scratch/fhirsmith-next/runs/<run-name>/` | Per-run evidence: `REPORT.md`, replay labels, raw timings, logs | workers |
| `~/hobby/.agent-scratch/fhirsmith-next-audit-1118/` | The four audit reports the agenda came from, and `work-*-REPORT.md` from early workers | workers |

Project state stays in these in-repo files, not in assistant memory.

**The loop for one piece of work.**
1. Coordinator adds a numbered row to the AGENDA task list and a row to its worktree table, then starts a
   subagent with a brief: goal, what is already known or ruled out, files to read, the rules below, the scratch
   folder for its report, and "commit locally, never push".
2. Worker works in its worktree, starts its own servers on its own ports, kills them by pid, writes
   `REPORT.md`, commits, and hands back a short summary.
3. Coordinator reviews: reads the diff, re-runs tests, compares replay labels call by call against the last
   accepted run, checks the official-suite counts, and checks that nothing is a stored answer or keyed to benchmark
   inputs. Worker numbers are recorded as worker-measured until re-run.
4. Coordinator merges into `agenda/integration` (`git merge --no-ff agenda/<name>`), runs
   `cargo fmt --check` and `cargo test --locked --all-targets`, updates AGENDA (task row, tables, log line with the
   real local time), and tells Josh the result in plain terms.
5. Anything that needs a decision goes to Josh as a question with the context needed to answer it (spec quotes
   verbatim, what FHIRsmith does, what the official test expects). Answers are recorded under "Decisions made".

**How correctness is tracked.** Three measures, each with a fixed denominator (definitions in `STATUS.md`):
- *Replay against current JS FHIRsmith* on the same data: 3,534 recorded IG Publisher calls, each labelled in
  `runs/<run>/labels-vs-status-js.jsonl` as match, ours-wrong, recording-differs-from-current-server,
  match-js-only or skipped. Last accepted run: `agenda-fixes-k1` (62 ours-wrong of 3,534). A new run is accepted by
  diffing its labels against that file call by call, not by comparing totals.
- *Official tx-ecosystem suite* through the Java runner (`tools/ecosystem_official.py`, validator jar at
  `~/hobby/.agent-scratch/listed-fast/wt/data/bin/validator_cli.jar`, fixtures from
  `~/.fhir/packages/hl7.fhir.uv.tx-ecosystem#current`).
- *Rust tests*: `cargo test --locked --all-targets` in the integration worktree.

**How performance is tracked.** Rules are Part 2 of AGENDA: answer caches off for headline numbers
(`--answer-reuse off`), non-repeating generated workloads, every timed answer checked against an oracle, ranges
not single numbers, and always beside current FHIRsmith (built-in and sqlite-v2 engines) and TermBox on this
machine. Tools are under `tools/measure/` on `agenda/integration`. Timings taken while other workers load the
machine are provisional.

**How upstream bugs are handled.** When a worker finds FHIRsmith doing something clearly wrong, Rust does not copy
it; a separate upstream worker reproduces it on upstream main, makes a small fix with a test on its own branch, and
writes a PR body with the exact request and before/after answers. The coordinator re-runs the new test, pushes the
branch to Josh's fork and opens the PR (standing authorisation for easy, clean bugs), then logs it in TRACKER and
AGENDA task rows. Behaviour the spec leaves open is reported, not fixed.

## 0. Update 22:17 CST: diffs branch merged

After the first version of this file, the diffs worker was resumed to verify its commit and it is now merged:
`agenda/diffs` `a20ffec` (replaces WIP `de8a949`, same code) -> `agenda/integration` **`dd74e02`**. Coordinator
checks on `dd74e02`: `cargo fmt --check` clean; `cargo test --locked --all-targets` 157 passed, 0 failed, 39
ignored; replay `runs/agenda-diffs-l1` identical to `agenda-fixes-k1` label for label (3,741 lines). Live lookup
answers (worker-run): `system=...v2-0006|2.4&code=FUL` gives 200 with no version and with `version=2.4`, 422 with
`version=0006`. Not re-run on the final binary: the 1,658-request translate comparison against live JS (the JS
sqlite-v2 server failed to start with `Cannot find module 'express'`). Where sections below say `31407c2` is the
integration head or that `de8a949` is unmerged, this supersedes them. `agenda/perf` `3bc3a50` is still WIP and
unmerged; rebase or merge it onto `dd74e02` before verifying. The worker added an untracked link
`~/hobby/fhirsmith-next-wt-diffs/state -> ~/hobby/fhirsmith-next/state` (a new worktree needs it to run the replay).

**Perf branch, 22:19 CST:** `agenda/perf` is now `794cb16` (WIP `3bc3a50` + merge of integration `dd74e02`): fmt clean, `cargo test --locked --all-targets` 158 passed, 0 failed, 39 ignored (coordinator-run). NOT merged into integration: the answers of the final version have not been compared with anything (only 635 EX04 answers on its first version), and no replay was run. To land it: build release, run the R4 replay (adapt `runs/agenda-diffs/scripts/replay_l1.sh`) and diff labels against `agenda-diffs-l1`, then run the worker's answer comparison across all text-filter cases, order off and on, with paging variants (commands in `runs/agenda-perf-2/REPORT.md`).

## 2. State of the two workers at stop

Both were told to stop, kill their servers by pid, commit locally (as `WIP:` if not known to pass tests), and write a
report. Neither is merged.

| Worker | Worktree / branch | Task | Report |
|---|---|---|---|
| Perf round 2 | `~/hobby/fhirsmith-next-wt-perf`, `agenda/perf` (branched at `31407c2`) | AGENDA task 45 | `~/hobby/.agent-scratch/fhirsmith-next/runs/agenda-perf-2/REPORT.md` |
| Answer differences | `~/hobby/fhirsmith-next-wt-diffs`, `agenda/diffs` (branched at `31407c2`) | AGENDA task 46 | `~/hobby/.agent-scratch/fhirsmith-next/runs/agenda-diffs/REPORT.md` |

State seen by the coordinator at 21:59 CST (both worktrees clean, one WIP commit each on top of `31407c2`):

- `agenda/perf` `3bc3a50` "WIP: test listed concepts against text instead of searching the whole code system".
  This is slow kind 1 below. Marked WIP by the worker: assume tests, replay and timings are NOT verified. Slow kinds
  2 and 3 are presumably untouched; check the diff.
- `agenda/diffs` `de8a949` "WIP: translate holds R4 maps to their declared source scope; lookup reads system|v...".
  Marked WIP: assume NOT verified. Other differences in the task 46 list are presumably untouched.
- Both workers have since written their reports (below).
- A `fhirsmith-next` process was still listening on 127.0.0.1:40455 (pid 4056306 at 21:59), not claimed by either worker in its hand-back. Confirm it is idle and whose it is before killing it; other node/java listeners on the machine predate
  this work and are not ours to kill.

**Perf worker handed back (22:05 CST), report written at `runs/agenda-perf-2/REPORT.md`:**
- `3bc3a50` holds only the fix for slow kind 1. Cause confirmed by profiling: `listed_text_hits` ran the
  whole-system ranked search and intersected afterwards. The fix searches within the listed ids, probes a large
  word posting per id when it is over 8x the ids in play, and adds a boolean name test (`NameTest`) that stems each
  distinct word once per request.
- Worker-measured single requests (release, reuse off, order off, machine load 5-9; the sqlite-v2 figures are from
  the earlier cost report, not re-timed): LOINC 32-row list with `in` 1.6 s -> 2-3 ms (sqlite-v2 ~2 ms); RxNorm list
  with `mg` 0.95 s -> 1.3 ms (~2 ms); RxNorm 33,340-code list with `amoxicillin` 155 -> 85 ms (50 ms); LOINC list
  with `creatinine` 110 -> 61 ms (35 ms); SNOMED 6,691-code list with `melanoma` 59 -> 26 ms (15.5 ms). Small lists
  are level with sqlite-v2; large lists are still behind.
- Verified: 635 EX04 answers compared on the FIRST version of the change, 0 different. NOT verified: the later
  `NameTest` and SNOMED display changes (only the unit test `name_test_agrees_with_rank` passes);
  `cargo test --locked --all-targets` was not run on `3bc3a50`; no full answer comparison (all cases, both pools,
  order off/on, paging variants).
- Slow kinds 2 and 3 were not started.
- Its servers (ports 51411, 51413) were killed.

**Diffs worker:** handed back (22:08 CST), report with resume commands at `runs/agenda-diffs/REPORT.md`.
`de8a949` is WIP: only the translate unit tests and `tests/lookup_piped_system.rs` were run (both pass). NOT run:
`cargo test --locked --all-targets`, `cargo fmt --check`, the R4 replay (`agenda-diffs-l1`), so label movements are
unknown. Its three servers were stopped. Per difference (all worker-reported, none reviewed by the coordinator):

| Difference | Status |
|---|---|
| `generalizes` total one higher in Rust (364) | Cause found; FHIRsmith omits the concept itself. Spec (R4, R5): "...including the provided concept itself (i.e. include ancestor codes and self)." Rust unchanged. No official case. |
| `$translate` with package maps (269) | Changed in `de8a949`; worker says all 1,658 probe translate requests now agree with JS sqlite-v2 on status, result and match count. 245: Rust did not hold a map named by `url` to its declared source scope in R4 (official case `translate-6b` covers it, so Rust was wrong). 24: declared scope is not a value set; Rust now answers JS's 404. |
| Search totals | Cause found; nothing for Rust to change. The probe's JS library listed `hl7.fhir.r4.core` twice (711 value sets doubled) and omitted six internal code systems. 24 by-url cases are a JS left match on `url`. |
| Three THO v2 `$lookup` with a version | Changed in `de8a949`: Rust reads `system|version` as JS does and gives JS's 422 on a conflict. Verified by its test only, not on a live server. |
| RxNorm VSAC text total (371 vs 373) | Not looked at. |
| Unpaged `v3-ActCode`; section 6 of `work-followups-REPORT.md` | Not looked at. |

FHIRsmith bug candidates from this worker (not yet reproduced on upstream main, not filed):
1. `generalizes` omits self: `tx/cs/cs-snomed.js:892`, `:3790-3791`, `tx/sqlite-v2/dialects.js:266`. Repro:
   `$validate-code` of 159108005 against an include with filter `concept generalizes 159108005` gives false.
2. Search by `url` is a left match: `tx/vs/vs-database.js:1366-1368` (from `8b89572f`). Repro:
   `GET /r4/ValueSet?url=http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1222.146` gives total 11.
   The code comments it as intended while `search.js:98-100` promises an exact match, so ask before filing.
3. `$lookup` with `system=X|v` and no `version` is refused:
   `GET /r4/CodeSystem/$lookup?system=http%3A%2F%2Fterminology.hl7.org%2FCodeSystem%2Fv2-0006%7C2.4&code=FUL` gives
   422 "Version inconsistent ... 2.4 vs " (`tx/workers/lookup.js:116` passes `''` for a missing version;
   `tx/provider.js:216` only accepts `null`). Rust does not copy this (answers 200, per the worker; not run by the
   coordinator). **Josh decided 2026-11-18: keep the lookup change in `de8a949` and file this upstream.** The
   change accepts `system|version` as FHIRsmith does: same version in both gives 200, a conflicting `version` gives
   FHIRsmith's 422 and message (a correct refusal, not a bug). To do: small upstream PR with a test (treat a
   missing `version` as absent), following the usual upstream-worker steps in section 1a.

**Answered 22:22 CST.** Josh decided (2026-11-18): (1) inline `conceptMap` maps are held to their declared source scope like any other map (as merged); (2) a map whose declared source scope is not a value set keeps FHIRsmith's 404 (as merged); (3) ValueSet search by `url` stays an exact match in Rust, and FHIRsmith's prefix match (`tx/vs/vs-database.js:1366-1368`, from `8b89572f`) goes to Grahame as a question, not a PR. No code change needed; the question to Grahame is not yet sent.

The questions as the worker raised them:
1. Should inline `conceptMap` maps also be held to their declared source scope? The worker applied it; JS ignores
   the parameter, so there is no JS answer to match.
2. Is the ValueSet `url` left match a bug or intended?
3. A map whose declared scope is a CodeSystem URL (IPS 1.1.0 absence map) now gives 404 as in JS, where Rust used
   to translate, including when the map is found by discovery. Acceptable?

Also seen: Rust rejects `_elements` on search, JS accepts it.

Review checklist before merging either (same as earlier rounds):
- answers unchanged where they should be: replay labels vs `runs/agenda-fixes-k1/labels-vs-status-js.jsonl`
  (62 ours-wrong, 3,071 match, 386 recording-differs, 15 match-js-only, 207 skipped), compared call by call;
- no stored answers, nothing keyed to benchmark inputs (Part 2 rule 2 in AGENDA);
- `cargo test --locked --all-targets` (integration at `31407c2`: 154 passed, 0 failed, 39 ignored) and
  `cargo fmt --check`;
- official suite unchanged: R4 1,492 pass / 217 fail / 79 other, R5 1,493 / 217 / 79 (2026-11-17 `#current` build);
- numbers the worker reports are worker-measured until re-run; say so in AGENDA.

## 3. fhirsmith-next (Rust server)

### Branches and worktrees (nothing is pushed; never push fhirsmith-next branches)

| Path | Branch | Head | Notes |
|---|---|---|---|
| `~/hobby/fhirsmith-next` | `main` | see `git log -1` | AGENDA.md, this file. Committing on main is fine. |
| `~/hobby/fhirsmith-next-wt-integration` | `agenda/integration` | `31407c2` | main + status + fixes `9bbe192` + measure + perf `4d1e7a1` + querycost `db8e60c`. The build to test and time. |
| `~/hobby/fhirsmith-next-wt-fixes` | `agenda/fixes` | `9bbe192` | merged |
| `~/hobby/fhirsmith-next-wt-perf` | `agenda/perf` | section 2 | round 1 merged (`4d1e7a1`); round 2 not merged |
| `~/hobby/fhirsmith-next-wt-diffs` | `agenda/diffs` | section 2 | not merged |
| `~/hobby/fhirsmith-next-wt-status`, `-wt-measure`, `-wt-querycost` | `agenda/status` `55a13fd`, `agenda/measure` `ad4015c`, `agenda/querycost` `db8e60c` | | finished and merged; removable |

### Rules Josh has set

- Oracle: current JS FHIRsmith on the same data. **Bias towards matching the official test when known, or FHIRsmith
  otherwise, unless there's a cost to it.**
- Do not copy outright FHIRsmith bugs; file them upstream as small PRs (standing authorisation for easy, clean bugs).
  Behaviour the spec does not clearly state: ask Josh first, with verbatim spec quotes, using AskUserQuestion with
  enough context.
- `default-to-latest-version` matches tx.fhir.org. Result order costs nothing by default (`fhirsmith_expansion_order`
  off). SNOMED English displays follow the #407 rule. ValueSet search hiding copies FHIRsmith. Resource ids copy
  FHIRsmith's scheme. XML out of scope. `$compare` later. Recordings are not a benchmark.
- Removed Rust-only parameters `default-canonical-version` and `incomplete-ok` (now accepted and ignored).
- No artificial limit on union size. The ~20 ms order-on sort of a very broad hierarchy is "okay for now".
- Keep `084d7ff` (unknown SNOMED concept in `in` follows the official test).
- Performance tables compare to current FHIRsmith and live in AGENDA. Plain terms ("a 3 ms lookup waits 1.5 s
  behind a batch"), ranges, first use and repeat separate.
- Agents commit locally and never push; the coordinator reviews. No model ids or session ids in commits or PR
  bodies. Commits end `Co-Authored-By: Claude <noreply@anthropic.com>`.

### What landed this session (all in `agenda/integration` `31407c2`)

- **Union paging (perf round 1).** `direct()` in `src/engine/expand.rs` pages a run of adjacent same-system,
  same-version, filter-only includes through `view.page_union` (`native_run` helper) from edition ids.
  `is-a`/`descendent-of` closures are probed instead of expanded when the set so far is smaller. Worker-measured,
  release build, reuse off: two-include union 470-500 ms -> 1.3-2.3 ms (order off), ~20 ms (order on);
  attribute + hierarchy 52-62 -> 0.5 ms; 4,112-request EX02/EX05 sample 23.9-25.6 s -> 3.5-4.0 s; 12,276 answers
  compared, 0 different. Report: `runs/agenda-perf-union/REPORT.md`.
- **600,000 limit removed on that path.** Unions of 734,475-776,344 members (SNOMED UK 20230412) were 422, now
  2.2-3.0 ms (order off), 29-52 ms (on). sqlite-v2 75-245 ms; built-in 33-57 ms page 1 and 2.3-7.5 s on first use of
  count=0 or a deep offset. The limit (`MAX_WALK_KEYS`, `check_walk`) remains on listed codes, nested imports,
  non-adjacent includes, excludes and text filters (AGENDA task 43, agenda item B).
- **Parameter and id follow-ups** matched to JS: v2 `url|version` split; `ValueSet/$validate-code` with no code
  (422 by url, 400 by id); lenient booleans; last repeated GET parameter wins; `tx-resource` version choice;
  `filter` + `offset` omits `total`; `warning-experimental` on `ValueSet/languages`; `v3-ActCode` paging order.
  Reports: `~/hobby/.agent-scratch/fhirsmith-next-audit-1118/work-ids-params-REPORT.md`,
  `work-followups-REPORT.md` (section 6 lists generic differences not yet handled).
- **Per-request cost report** (build `efa94af`, 20,458 requests one at a time against four servers):
  `runs/agenda-querycost/REPORT.md`, with `kinds.tsv` and raw `*.jsonl`. Tools in `tools/measure/query_cost*.py`.
  Rust was slower in 114 request kinds vs sqlite-v2 (faster in 153), 32 vs built-in (165), 64 vs TermBox (222).

### Slow kinds still open (ranked; this is perf round 2's brief, task 45)

1. Listed LOINC/RxNorm value set (VSAC by URL) plus a one-word filter matching 10,000+ concepts: 310-683 ms vs
   sqlite-v2 1.9-9.8 ms. Hypothesis, not confirmed by the coordinator: `listed_text_hits` (`src/edition.rs` ~820-856)
   runs the whole-system ranked search and then intersects.
2. Text filter over two or three whole systems: 73-484 ms vs TermBox 5-43 ms.
3. RxNorm include with two filters: 2.6-22 ms vs sqlite-v2 0.6-1.5 ms (`sql_page_in_language`, `src/edition.rs`
   ~1262-1269, builds the whole set per filter).
4. Lookups and validates 0.05-0.3 ms slower; not pursued.

### Answer differences still open (task 46 brief)

- `generalizes` filter total one higher in Rust than FHIRsmith (364 requests).
- `$translate` with package ConceptMaps: 262 of 923 differ (e.g. IPS `loinc-smoking-status-to-snomed-ct-uv-ips`,
  LA15920-4: Rust and TermBox true, FHIRsmith false). Which side is right is not established.
- Search totals (FS01), three THO v2 lookups with a version, one RxNorm list total.
- Unpaged `v3-ActCode`: JS flat 1,302, Rust nested 1,300.
- Also unfinished: four THO value sets with R5 `compose.property` on `/r4`; ICD-11 Foundation and ICF not loaded;
  capability `documentation` strings; 40 metadata calls still differ.

### Design agreed, not built

- **Task 48: text filter as one more id set.** Josh asked for a generic approach, not a cache and not a per-shape fast
  path. The design is in `AGENDA.md` Part 3, "B+E design note": text is a leaf in the composition tree, the smaller
  side of an intersection drives, pages stop early. It covers lists, filters, implicit value sets, ECL, VCL and
  multi-system text. Three assumptions are listed there to check in the code first. The unmerged `agenda/perf` fix
  is one special case of it; decide whether to land that as a stopgap or go straight to this.

### Not started

- **Task 47:** re-run the official suite on the newest `#current` build and record suite commit and build date
  beside the counts. We already run `#current` (the cache holds the 2026-11-18 19:28Z build, 47 suites / 1,808
  cases; refresh it first, upstream main has 48 suites / 1,863). The "1.9.3" printed in our reports is a fixed label
  in the suite's `tests/history.json`, not a version. `docs/history/ECOSYSTEM-QA.md` and `docs/history/workplan/WORKPLAN.md` still say "tests 1.9.3"
  and should name the build date instead. Runner: `tools/ecosystem_official.py`; do not run while timing.
- **Task 17:** clean timed run of the merged build against FHIRsmith built-in, sqlite-v2 and TermBox on a quiet
  machine, table in AGENDA, giant-set requests as their own row. All post-merge numbers so far are worker-measured.
- Tasks 10, 18, 19-23 (architecture A-I), 24, 25, 28, 33, 43: see the AGENDA task list.

### Storage facts (Josh asked)

SQLite only: read-only edition files with `PRAGMA query_only=ON; PRAGMA mmap_size=268435456` (`src/edition.rs:96`,
`src/layer_store.rs:48`); `.ordinals` and word-index sidecars are SQLite; closures are portable-Roaring blobs read
in place (`src/edition/bitmap.rs`); per-edition heap holds the rank vector, filter sets, probe bits and folded names.
Agenda items G (package catalog on disk) and H (memory-mapped hot structures) are not started.

### FerroTERM comparison (done, read-only)

Report: `~/hobby/.agent-scratch/rust-tx-compare/REPORT.md` (clones beside it; untrusted, never built or run).
FerroTERM is BUSL-1.1: ideas may be reimplemented, no code copied. Correction to that report: it says our suite is
"1.9.3" and older than theirs; in fact theirs is pinned to a 2026-11-02 suite commit and ours is the newer
`#current` build. fhirsmith-next declares no licence.

## 4. Upstream FHIRsmith (HealthIntersections/FHIRsmith)

In `~/hobby/fhirsmith-main` the upstream remote is `origin` and Josh's fork is `fork`. Node 24:
`export PATH=~/.nvm/versions/node/v24.16.0/bin:$PATH`. The tx test runner uses port 9095: one run at a time.

| PR | What | Branch (fork) | State at ~21:40 CST |
|---|---|---|---|
| #405 | Engine PR (draft), sqlite-v2 code systems | `feat/sqlite-v2-code-systems` | open draft, all checks green, 2 comments |
| #407 | SNOMED dialect display | | open, green |
| #408 | `"version": null` in search | | open, updated from main, Test running |
| #409 | version 'undefined' in a validate message | | same |
| #410 | contradictory valid-versions message | | same |
| #412 | xsct resource id (`x-xSCT-...`) | `fix/snomed-xsct-id` `3db904bb` | open, Test running |
| #413 | `sort=prop:` 500 | `101af002` | same |
| #414 | ExpansionProfile `profile` 500 -> 400 | `21917375` | same; 400 vs ignore left to Grahame |
| #415 | search `_id` ignored | `29b2506e` | same |
| #416 | text filter on a provider with no text search: 500 -> 422 | `fix/text-filter-not-supported` `ba845e97` | opened ~21:40 |
| #411 | (Grahame's) | | merged as main `b98a7bf5` |

Work area: `~/hobby/.agent-scratch/upstream-1118b/` (`REPORT.md`, one worktree per branch, `<name>-body.md`,
`evidence/`).

Looked at and not filed:
- `vs-package.js` skipping value sets that contain non-ValueSet resources: deliberate (Grahame `e6475339`).
- POST with a Parameters body ignores the query string (`tx/workers/worker.js` `buildParameters`; a form or resource
  body does merge it). R4 and R5 operations pages do not say. Question for Grahame, not a fix.
- Whole-system walk skipping concepts in a parent cycle: scan of 25,678 package code systems found none.

Open on #405: Josh has not approved posting `~/hobby/.agent-scratch/review-405a/reply-1.md` / `body-2.md`. The B15
line in it needs updating (fixed upstream by #411, now merged). Possibly mention the runner 7.0.5 `200|4xx` gap.

## 5. Questions waiting on Josh

- Transaction support (proposal: do not implement); system-level operations and other capability fields (task 35).
- IKNL #138 upstream report; LOINC language-pack `en` designation question.
- Delete `/media/barracuda/snomed-dialect-1118` (~2 GB)? Remove leftover worktrees under `main-official-1118` and
  `js-quirks-1118/baseline-main`?
- Share sqlite-v2 edition files between the JS engine and Rust (AGENDA "Decisions still open").
- Whether to ask Grahame about the POST Parameters body / query string behaviour.
- Task 28: list of suspected FHIRsmith bugs for Grahame (worker bug lists now feed it).
- Later: B-list main PRs after Grahame's reply; SNOMED `0` code-prefix bug; issues-register edits
  (`~/hobby/.agent-scratch/register-pending-1114.md`); Grahame's production traffic log.

## 6. Environment notes

- Scratch under `~/hobby/.agent-scratch/`, never `/tmp`. Local time is CST (UTC-6). Disk had 105-107 GB free.
- Kill processes only by explicit pid. Slow jobs run in the background with progress reports; per-step timeouts.
- Check for stray servers before timing anything: `ss -ltnp | grep -E 'node|fhirsmith|java'`.

---

## Hand-back, November 19, 2026 — terminology architecture, local TermBox, and VSAC

**The selected correctness and performance changes are on local `main`.** The original `agenda/perf` work reached `2b42b38` and was merged through integration. The selection operators and ValueSet rendering fixes landed at `615c116`. Shared concept-name search landed at `6f3fcef`. The two VSAC changes from this hand-back are `0156b01` (standalone importer) and `a50f6ef` (benchmark profile and HTTP checks). This checkout has no Git remote configured.

### Architecture and experiments

We tested a general way to combine text with ValueSet selections supplied by lists, hierarchies or expressions. Edition-scoped concept IDs let the engine intersect selections and defer building full FHIR rows until it knows the requested page. An installed ValueSet, an inline ValueSet and a private session can use the same operators. For explicit lists, the server preserves source order and annotations. Broader edition searches retain their provider's ranking and eligibility rules. [Selection design and promotion](../../benchmarks/selection-promotion.md) · [Filter semantics tested](../../benchmarks/selection-search-scope.md)

The positional SQLite FTS5 prototype could combine text and relationship filters. Rust and SQL found the same candidate IDs on 128 combined-filter inputs. The intersection timings were close, but replacing whole-edition search regressed SNOMED search and introduced another index lifecycle. We kept the ID boundary and landed the shared name postings for listed RxNorm, packaged CodeSystems and scoped supplements. This also fixed the missing active RxNorm `104884` and language-sensitive lookup of names on lists. Three experimental branches remain unmerged (`architecture/designation-search`, `experiment/rx-listed-membership` and `fix/listed-rx-membership`). The latter two led to the landed RxNorm implementation. [FTS5 comparison](../../benchmarks/designation-search-trial.md) · [Shared names, correctness, and startup costs](../../benchmarks/shared-concept-names.md)

### What the measurements establish

| Workload | Result and interpretation |
|---|---|
| Local TermBox, all 20 published families | Each stack ran alone on the same three physical cores, NVMe and uncapped 62.7 GiB host. Rust answer reuse was off. At 50 clients Rust had lower raw HTTP p95 in all 20. Six original mixtures had assertion failures on one or both engines. Among the 16 families with matching positive result fields on identical inputs, Rust had lower p95 in both rounds for 15. Catalog search split the rounds. |
| Text search and supplements | On 53 multisystem text queries producing equally sized pages, Rust p95 was 123–126 ms versus 143–154 ms on local TermBox. None of the sampled nonempty pages had identical ordered codes. Both servers supplied an installed Uzbek designation through lookup. In the supplement-only text-filter controls Rust found the concept and TermBox returned an empty page. |
| Publisher and interactive traffic | The shared-name change preserved statuses and normalized bodies across all 3,948 recorded Publisher requests. That stream contained no expansion with an operation-level text filter. Separate EHR, agent and backend workflows exercised typing, lookup and validation. First useful suggestions and concurrent EHR tail latency remain important targets. |

The local scorecard records p50 and p95 by family, upstream assertion failures, and two rounds on identical checked inputs. Use it for the same-machine comparison. [Local scorecard](../../benchmarks/local-termbox-round0.md) · [Publisher and interactive measurements](../../benchmarks/shared-concept-names.md#publisher-and-interactive-workloads) · [Interactive workload results](../../benchmarks/workloads/interactive-baseline.md)

### VSAC coverage and the full sync

All 40 failures among the 279 distinct LK03 requests came from requests for SOPT 9.2 and CDC NHSN 2023-04. The fixture had omitted both CodeSystems. Adding their complete NLM API resources fixed every lookup on the existing engine. The corrected 50-client rerun had zero HTTP errors across 857,143 Rust requests, with p95 **4.22 ms Rust vs 13.28 ms local TermBox**. [Coverage investigation and rerun](../../benchmarks/local-termbox-round0.md#package-code-lookup-coverage)

The standalone adapter now exports current or pinned CodeSystems, preserves each source's content mode and reports which editions satisfy direct ValueSet dependencies. The selected deployment has 85 NLM ValueSets and four NLM CodeSystems. The benchmark also installs independently sourced complete CDCREC 1.3. NLM's 1.4 publication supplied one concept from a stated 1,324. Unversioned queries use 1.3 for this profile, while a caller requesting 1.4 gets that edition's actual contents. All 289 HTTP checks passed, including every LK03 request and complete membership of the two race expansions (1,279 and 5). The matrix runs these checks in a separate process before timing. The repository test run passed 52 Python tests and 166 Rust tests, with 45 Rust tests marked ignored. [Reproduce the profile](../../benchmarks/round0-source-profile.md) · [HTTP ledger](../../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/matrix/catalog-preflight.json)

**The full current NLM catalog was still outstanding at hand-back.** The previous FHIRsmith mirror contains 40,267 historical ValueSet versions across 18,176 canonicals. Its last successful sync was June 22. On November 19 the fresh full-catalog attempts reached NLM over TLS and timed out before receiving either resource inventory. At 3:53 p.m. CST both downloads had accepted zero bodies. Even the public capability request timed out after 135 seconds. The cause of the timeout from this host is unresolved. At 3:57 p.m. CST the user canceled the stalled sync. Both downloaders and the publication watcher exited, their locks were released, and the local checkpoints were retained. The publisher writes `full-publication.json` after matching opening and closing inventories and independently verifying all packaged bodies and digests. The live receipt establishes completion. Scope is every current FHIR resource NLM exposes, including any declared fragments. [Full sync status, restart and receipt locations](../../../.agent-scratch/fhirsmith-next/runs/vsac-full-current-20261119/README.md) · [Mirror provenance](../../../.agent-scratch/fhirsmith-next/runs/vsac-full-current-20261119/provenance.json)

### Remaining experiments

The next two architectural experiments are demand-driven resolution of large inline Publisher inputs (agenda item 51) and replaying the same interactive edits alone and interleaved with expensive searches (item 55). The first targets the 11 matched inline validation requests that measured 73.3 ms Rust vs 10.1 ms local TermBox at p95. The second separates queue delay from retrieval time. Richer public text syntax and outstanding conformance differences remain separate work. No production merge is pending from the completed search trials. [Overall agenda](../../AGENDA.md#one-search-index) · [Publisher validation evidence](../../benchmarks/selection-promotion.md#ig-publisher-traffic)
