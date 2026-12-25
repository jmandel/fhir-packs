# Task 194: review of the Rust/JS parity tooling branch

Date 2026-12-02. Branch `parity/upstream-rust-tooling`, pinned at `e199d66`; base `c406b17`. Commits covered: `8b416d6`, `9e04d43`, `510df1f`, `9f84cf5`, `caf6164`, `20c9ac4`, `3d245cc`, `e199d66` (about 39,000 added lines: `crates/tx-import`, `crates/tx-fuzz`, server changes, triage docs).

## How it was checked

- Four read-only reviewers, one per area: sync/CLI, importers and writer, fuzzer, server `src/` and docs. Nothing was built and no server was run.
- Each finding below carries one of three labels:
  - **confirmed** — I read the cited code or recomputed the cited numbers myself;
  - **run** — I ran a query against real data;
  - **reported** — the reviewer's claim, not re-checked by me.
- No finding here was reproduced by running the branch's binaries. Treat every behavioural claim as a code-read until a test shows it.

## Overall

The new code is careful where it was checked in detail: the roaring encoder, the writer and index builder, the SNOMED port, atomic file replacement and sha256 checks are all correct on the read. The server changes add no answer caches, no `unsafe`, no weakened tests, and the main merge is clean.

The problems are of three kinds:

1. **Claims run ahead of evidence.** "Pure-Rust editions at parity", "prove --upstream-order", "close remaining parity gaps" and "all 34 issues reproduced live" are not supported by recorded runs.
2. **The fuzzer's score leaves out real disagreements.** Several rules drop cases from the count without looking at what Rust returned.
3. **The sync tool trusts its feed and its output directory too much.** A bad feed can delete a directory; `--delete-sources` can delete user files.

Not ready to merge to main as is. The list under "Suggested fixes" is ordered by what I would require first.

## Findings

### 1. Edition sync and CLI (`crates/tx-import/src/sync.rs`, `main.rs`)

| # | Severity | What goes wrong | Where | Status |
|---|---|---|---|---|
| A1 | High | Package id and version are taken from the feed `<title>` unchecked and joined into a path. `unpack_tgz` then removes that target directory before renaming the new one in. Plain `http` feeds are accepted. A tampered feed can therefore replace any existing `<a>-<b>` directory under the packages dir that lacks a `package.json`, and `..` in the title is not rejected. | `sync.rs:1241-1266`, `:2378`, `:2321` | confirmed |
| A2 | Medium | `--delete-sources` deletes any file under `<out>/sources` and `<out>/packages`, including files the user put there. The branch's own test shows a user file being removed. | `sync.rs:2905`, `:2957`, `:2981`, test `:3813` | confirmed |
| A3 | Medium | The `-y` overwrite guard applies only when DEST ends in `.db`. With a directory DEST (the documented usage) and on every `sync` path, an existing edition of the same name is replaced silently. | `main.rs:245`, `writer.rs:634` | confirmed |
| A4 | Medium | `-v` overrides the LOINC version with no check against the source's own version (JS throws on a mismatch). The old JS flag names and `--verbose` are rejected. | `main.rs` | confirmed |
| A5 | Medium | If the metadata fetch fails, sync falls back to downloading every archived version. | `sync.rs:1814`, `:1360` | reported |
| A6 | Medium | Only a connect timeout is set: no read timeout, no size caps, no retries. Library, npm and CPT-fallback installs are not checksum-verified. | `sync.rs` | reported |
| A7 | Low | `reindex` rewrites an edition in place with the journal off; a crash mid-run leaves a corrupt file. | `main.rs:297` | reported |
| A8 | Low | No recorded output of a sync against the live feed; the tests use a loopback mock. | — | reported |

Correct on the read: tmp-file-then-rename writes, sha256 checks where present, nothing touches `~/.fhir`, the only shell-out is `tar`.

### 2. Importers, writer, roaring encoder (`crates/tx-import/src/importers`, `writer.rs`, `roaring.rs`)

Context: only ICD-11, NDC, OMOP and UNII had Python converters. SNOMED, LOINC and RxNorm editions were built by the JS importers, so the Rust versions of those three are ports of JS.

| # | Severity | What goes wrong | Where | Status |
|---|---|---|---|---|
| B1 | High | Nothing shows that a Rust-built edition equals the Python/JS-built one. The seven importers have no tests. The writer has one smoke test. The roaring test decodes with the project's own reader. No row comparison between old and new files exists. | `grep '#[test]'`: 0 in every `importers/*.rs` | confirmed |
| B2 | High | The fuzz run cited as evidence is not a before/after. `run-v2-pure-rust-editions` used seed 20261202 with 5,500 cases; `run-v2-upstream-order-final` used seed 20261206 with 5,482. On those different requests SEMANTIC_DIFF went from 77 to 111 and ORDER_ONLY_DIFF from 1 to 2. Nothing explains the change. | both `summary.json` files | confirmed |
| B3 | Medium | The SNOMED importer adds two catalog properties, `descModuleId` and `descEffectiveTime`, that the JS importer does not write. The server answers ECL `{{ D moduleId … }}` and `{{ D effectiveTime … }}` only when those names exist. The same release therefore behaves differently by which tool built it, and every later property id shifts by 2. This extends the frozen `tx-terminology/1` contents and is not in `FORMAT-COMPAT.md`. | `snomed.rs:2274-2289`; `src/edition/ecl/meta.rs:165-217, 498-516` | confirmed (importer side); reader side reported by two reviewers |
| B4 | Medium | RxNorm atom relationships are on by default in Rust and off by default in JS. A default Rust file answers `REL/RELA = AUI:<rxaui>` filters that a default JS file refuses with 422. | `main.rs:207`; JS `import-rxnorm-v2.module.js:298` | confirmed |
| B5 | Medium | LOINC and RxNorm item ids are numbered in source order; JS numbers by concept id first. Item ids, full-text row ids and the order of languages in meta differ. | `loinc.rs:928-970`; `builder.js:437` | reported |
| B6 | Medium | RxNorm `RELA@REL` property ids come out in sorted order, not JS's first-seen order. Rust also writes empty `AUI:` union rows that the JS builder refuses to produce. | `rxnorm.rs` | reported |
| B7 | Medium | The writer sets `temp_store=MEMORY`, so VACUUM and index sorts on 1–1.3 GB files are held in RAM. The SNOMED cache (up to about 1.8 GB) is read whole. On a 62 GiB box with no swap this matters when imports overlap. Not measured. | `writer.rs:359`, `snomed.rs:1776` | confirmed (pragma); effect inferred |
| B8 | Low | RxNorm: the source db has no STYPE columns, so Rust treats "an atom id is present" as "atom row", and the pre-scan does not skip atom rows. In the 03022026 release this changes nothing: of 5,659,513 atom rows, none has both RXCUIs filled. A release that fills them would change concept ids or abort the import. | `rxnorm.rs:403-431`, `:843-850` | run |
| B9 | Low | ICD-11, NDC, OMOP, UNII match Python on well-formed data. They differ on bad data: NULLs, REAL formatting (`1` vs `1.0`), ignore-and-continue where Python aborts, and `ndc.rs:446` panics on a package with no product. | — | reported |
| B10 | Low | An interrupted import leaves a multi-GB `<dest>.tmp`. The destination itself is never left half-written. | `writer.rs` | reported |
| B11 | Low | "Exact CRoaring portable format" is not byte-exact: on a size tie Rust writes an array where CRoaring keeps a run, and Rust run-optimises word bitmaps that JS does not. The decoded sets are equal. | `roaring.rs` | reported |

Correct on the read: the roaring encoder for every input the writer can produce; writer DDL, catalog columns, descendants passes, set kinds, FTS rows, ANALYZE/VACUUM/integrity check against `indexes.js`; SNOMED numbering, language refsets, display tiers, item rank, concrete values. `--upstream-order` is opt-in everywhere, and with it off ICD-11, NDC and OMOP output matches the old Python.

Not reviewed: `text_search::words`/`stem` against JS (word-index content); the SNOMED normal-form builder (`snomed.rs:1151-1768`); no edition file was opened to compare row counts.

### 3. Fuzzer (`crates/tx-fuzz`)

The headline recomputes correctly from the raw results of `run-rust-tx-fuzz-final`: 5,677 cases, 5,536 counted, 5,238 exact (94.62%), 261 remaining differences.

| # | Severity | What goes wrong | Where | Status |
|---|---|---|---|---|
| C1 | Medium | Redirects are never compared. The HTTP client is built without a redirect policy, so 3xx responses are followed. The redirect case recorded 301/301 under the Python fuzzer and 200/200 under the Rust one; no 3xx appears in 5,677 results. | `main.rs:226`; no `redirect` setting in the crate | confirmed |
| C2 | Medium | "Upstream bug" rules drop a case from the count without checking Rust's answer: rule 003, `js_500`, rule 030. 99 cases leave the count through bug rules. Examples given: `vcs-r4-00007` (different error codes for an unknown code system); `pdeep-r4-00075` (JS 500, Rust 200 with an empty expansion, for language `notalang`). | `comparator.rs:1488`, `:1298`, `:1430` | confirmed (rule code); cases reported |
| C3 | Medium | A JS transport error or timeout is classed `ORACLE_OFFLINE` and excluded. The Python fuzzer counted these as differences. Six `$compare` cases fell out this way. If the JS server died mid-run, every later case would be excluded and the score would not move. | `comparator.rs:1737` | confirmed |
| C4 | Medium | All 36 HGVS cases are excluded because the JS side needs the network, yet the report says "Coverage Alerts: None". | report | reported |
| C5 | Low | Both servers returning 500 counts as exact (4 cases) while the report says "Rust Server Errors 0". | — | reported |
| C6 | Low | `--fail-on-diff` is gone: a run exits 0 whatever it finds. | no match in crate | confirmed |
| C7 | Low | `--allow-extra-properties` use is not recorded in the run output; failed tasks are dropped silently. | — | reported |
| C8 | Low | Inputs are sampled from the Rust editions, so codes that only JS knows are never asked. | — | reported |
| C9 | Low | The network blocker for the JS server is still loaded from `~/hobby/fhirsmith-harness/common`, outside the repo. It fails closed if missing. | — | reported |

Safety is sound on the read: requests are built for loopback only, the JS server is blocked from the network, cleanup kills only the processes it started. "Answer reuse" log lines in fuzz output come from `src/main.rs:154/234` and exist on main too.

### 4. Server `src/` and docs

| # | Severity | What goes wrong | Where | Status |
|---|---|---|---|---|
| D1 | Medium | `docs/upstream-triage-consolidated.md` says all 34 issues were "independently reproduced live" at `ed76351`. Several are not: the LOINC `localNote` expand item and the URI part did not reproduce in my task 193 runs; 042–044 have no run at that commit; A13 cites a `$lookup` repro where only `$closure` was shown. The fuzz oracle is in fact `dd79eac`. | doc line 3 | confirmed |
| D2 | Medium | `9e04d43` marks `loinc-00578` and `ecl-00341` closed with no recorded run after the fix. The ECL fix works only on tx-import-built SNOMED editions (see B3). | — | reported |
| D3 | Medium | The reader now acts on meta `refsetOrder` and on the two description properties, all written only by this toolchain. This is a shared-format matter and needs Josh's decision. | `format1.rs:711-743`; `ecl/meta.rs` | reported by two reviewers |
| D4 | Medium | Two behaviours key on system URLs, against the "behaviour from edition data" rule: ICD-11 search tie-break by URL prefix, and LOINC link order by `self.system == LOINC`. The catalog already has `property.ordered` for the LOINC case. Both are behind `fhirsmith_expansion_order`. | `src/edition/search.rs:1093`; `src/edition/facts.rs:1877` | confirmed |
| D5 | Medium | "ORDER_ONLY_DIFF 17->1" has no recorded 17. Recorded runs show 16, 11, then 1 on one seed; the Rust tool's own run shows 9. Two of the 11 were fixed in `validate.rs`, not by ordering. | run summaries | confirmed (counts) |
| D6 | Low | Root `cargo build`/`cargo test` now builds and tests both new crates, and the server's public API widened (`edition::bitmap`, `text_search::{words, primary, stem}`) to serve them. | `Cargo.toml` | reported |
| D7 | Low | No positive test for the ECL description filters; stale comments (`catalog.rs:2054`, ledger row 012). | — | reported |

Clean: no new bug emulation, no answer caches, no `unsafe`, no weakened tests, merge `9f84cf5` clean, new crates add no dependencies to the server binary.

## Suggested fixes

In the order I would require them before merge.

**Safety (sync)**

1. Validate feed package id and version against a strict pattern (`[A-Za-z0-9._-]+`, no `..`, no separators), and check the joined path stays inside the packages dir. Refuse `http` feeds unless a flag allows them. (A1)
2. Have `--delete-sources` remove only files this run downloaded, tracked by a manifest it writes. (A2)
3. Apply the `-y` guard to the resolved output file on every path, including directory DEST and `sync`. (A3)
4. On metadata failure, stop with an error; do not widen the download. Add read timeouts, a size cap and checksum checks for every install. (A5, A6)
5. Make `reindex` write a copy and rename. Remove `<dest>.tmp` on failure. (A7, B10)

**Evidence for "parity"**

6. Add a row-level comparison tool: build each edition with Rust, compare against the existing file table by table, with documented allowances (item id numbering, compact JSON, the two SNOMED properties if kept). Record its output for all seven systems. This is the test that B1 lacks.
7. Re-run the fuzz on the same seed and case count against old and new edition files, and explain every case that changes. (B2)
8. Record a run after each claimed fix (`loinc-00578`, `ecl-00341`). (D2)

**Format and behaviour**

9. Decide the `descModuleId`/`descEffectiveTime` and `refsetOrder` additions (Josh). If kept: document in `FORMAT-COMPAT.md`, declare the capability in catalog or meta data, and append the properties after existing ones so ids do not shift. (B3, D3)
10. Replace the two system-URL checks with edition data: `property.ordered` for LOINC links; a behaviour flag for the ICD-11 tie-break. (D4)
11. Default RxNorm atom relationships to off, matching JS, or state the difference where editions are documented. (B4)
12. Match JS item numbering and `RELA@REL` property order for LOINC and RxNorm, or list them as accepted differences in the comparison tool. (B5, B6)
13. Guard the RxNorm pre-scan against atom rows carrying RXCUIs (skip rows with either atom id). (B8)

**Fuzzer scoring**

14. Disable redirect following. (C1)
15. Make each bug rule require Rust's expected answer before excluding a case. (C2)
16. Count JS transport errors as differences, and stop the run if the oracle stops answering. (C3)
17. Report excluded families as coverage alerts; count both-500 as a Rust server error; restore `--fail-on-diff`; record every comparison flag in the run output. (C4–C7)

**Claims**

18. Correct the triage doc header and per-item statuses; state the real oracle commit. Reword commit-level claims in the branch summary: 261 differences remain; ORDER_ONLY went 11 to 1 on one seed. (D1, D5)

**Resource use**

19. Drop `temp_store=MEMORY` in the writer, or set it per step, and measure peak memory for the SNOMED import. (B7)

## Open questions for Josh

- Format additions (item 9): accept, reject, or redesign as declared capabilities?
- Should these findings go to the parity session as they stand?
- Should the public server API widening for the two crates (D6) stay, or move the shared code to a small library crate?
