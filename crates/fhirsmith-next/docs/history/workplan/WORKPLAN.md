# Terminology server workplan

The [implementation log](../IMPLEMENTATION-PLAN.md) tracks the VSAC adapter, terminology correctness, IG Publisher replays and performance work.

The [Publisher replay](../REPLAY.md) defines strict comparison and optional flags. Its [per-call adjudication](../PUBLISHER-ADJUDICATION.md) retains historical differences, including differences attributable to data. Run registers below name a different binary per row; the 2,773 strict matches are out of 3,534 replayed calls, the test counts (92, 100, 137) are for the binary of that row, and the 1,516 official cases are 39 of 47 published suites. Current results for one binary are in [STATUS.md](../../../STATUS.md). The [official runner report](../ECOSYSTEM-QA.md) measures a separate workload.

[docs/history/workplan/WORKPLAN.json](WORKPLAN.json) is the machine-readable tracker. After editing this file, run `python3 tools/sync_workplan.py` and include both files in the change. The checker runs on pushes and pull requests. Each issue-state change adds a UTC snapshot to `history`. Its `remaining` count includes open and in-progress items. The first snapshot establishes the observed inventory. The separate `replay_runs` series tracks strict matches and mismatches by binary, preserving each run’s denominator and comparison flags. R5 has independent `r5_replay_runs` and `r5_official_runs` series. The dashboard can show either release’s failure evidence.

To read the burndown series as timestamp, remaining issues and total identified issues:

```sh
jq -r '.history[] | [.at, .counts.remaining, .counts.total] | @tsv' docs/history/workplan/WORKPLAN.json
```

## Open checks in priority order



- [ ] **TX-058 · Measure unseen requests and isolate result-cache effects**
  - **Next check** · Benchmark methodology · Start with FS01, LK01–LK04, EX03, EX04 and EX07. Separate exact HTTP responses, ranked term results and filtered ValueSet ordinals from reusable indexes over terminology facts. Include unseen codes, terms and inline definitions at 50 clients with warm edition data, explicit first-use and repeat samples, hit/miss counters and cache-bypass controls. Retain the original Round 0 workload and Publisher session order as separate service measurements.
  - **Close when** · Report hit rates, hit/miss and overall p95 with sample counts, matched ordered answers and 50-client bypass measurements. Publish first-use results on the same machine and label the published TermBox comparison as repeated-pool performance. [Corrected scorecard interpretation](../COMPOUND-QUERY-EXPERIMENTS.md#all-20-published-termbox-targets)
  - **2026-11-18 · First control.** For LK01 at 50 clients the same warm binary measured 5.53/5.59 ms with encoded HTTP responses and 16.42/15.58 ms with those responses bypassed. The published target is 13.69 ms. All 2,000 responses matched across modes. [Measurements](../../../benchmarks/lk01-response-cache.json)

- [ ] **TX-056 · Integrate source-verified operators for new inline ValueSets**
  - **Next check** · Query execution · Stage ordered hierarchy union/exclusion, candidate-list membership and guarded typed traversal independently on main. Recheck the short-list waves, the post-repair two-hop tail and the same whole-workload scorecard. [Verified prototypes](../COMPOUND-QUERY-EXPERIMENTS.md)
  - **Close when** · Each selected operator preserves normal R4/R5 behavior and adjudicated answers and retains its first-use benefit under both process orders. Record a separate decision for scoped text pages and repeat-page reuse.

- [ ] **TX-057 · Reduce mixed Publisher expansion and validation tails**
  - **Next check** · Publisher performance · Instrument selection, language-aware page projection and response writing on the 62 output-heavy R4 development tail expansions. In parallel, measure request parsing, session binding and membership on the validation and batch tail. Compare complete development and held-out traces after each experiment. [Measured tail composition](../../../benchmarks/compound/publisher-tail/REPORT.md)
  - **Close when** · Compare ordered page projection and grouped validation against the current server on the actual session traffic, with paired p50/p95/p99 across both process orders and strict preservation checks.

- [ ] **TX-053 · Reduce held-out R5 Publisher p95**
  - **Next check** · Publisher performance · Profile the requests that set the 95th percentile in the 137-call R5 evaluation trace. Preserve original order, returned fields and session state. Use build-order reversals and compare time in serialization, scheduling and private-resource handling.
  - **Close when** · Repeat the workload with matching normalized answers and show a reproducible reduction against the reviewed Rust baseline. Report p99 and the development split alongside p95.
  - **2026-11-18 · Measured.** Three reverse-order pairs gave median-run p95 of 6.49 ms on the previous Rust build and 7.06 ms with catalog indexing. P99 improved in each pair. Only three terminology-capability requests entered the changed catalog methods. [Publisher distributions and controls](../IMPLEMENTATION-PLAN.md#publisher-performance)

- [ ] **TX-054 · Test the immutable installed catalog through FHIR HTTP**
  - **2026-11-18 · Deferred.** Prioritize query execution and mixed Publisher tails. Revisit this optional storage path when catalog startup, memory or real resource-read traffic motivates it.
  - **Next check** · Resource catalog · Mount a compiled catalog for a large installed package. Exercise complete REST pages and exact-version reads while preserving private overlays, release-specific defaults and decoded clinical definitions.
  - **Close when** · Measure RSS, startup with integrity verification, and first-use and warm p95 on identical HTTP responses. Include small and deep pages, session shadows, historical ID collisions and inline expansion.
  - **2026-11-18 · Storage experiment.** The 40,267-version mirror yielded 12,024 equal in-process answers across four arms. Returning serialized bodies reduced warm p95 for a 1,000-row page from 38.76 ms to 5.74 ms. On-demand JSON decoding took 66.40 ms. [Measurements and design](../IMPLEMENTATION-PLAN.md#large-package-catalog-experiment)

The architecture experiments share a frozen source snapshot and the earlier benchmark binary. [Assignments](../ARCHITECTURE-EXPERIMENTS.md) · [Execution register](../ARCHITECTURE-EXPERIMENT-RESULTS.md) · [Coordination run](../../../../.agent-scratch/fhirsmith-next/runs/architecture-coordination-GSsgz5)

The 20-case tail-latency study measures the published TermBox targets and three Publisher replays on one frozen binary. [Distributions and architectural proposals](../TAIL-LATENCY.md) · [Run directory](../../../../.agent-scratch/fhirsmith-next/runs/p95-workloads-0LxU21)

The ad hoc intersection planner has a paired R4/R5 check using anonymous inline definitions, a 30-code list, and the International SNOMED clinical finding hierarchy. [Results and reproducer](../BENCHMARKS.md#inline-list-and-hierarchy-intersections) · [Run directory](../../../../.agent-scratch/fhirsmith-next/runs/ad-hoc-planner-7qBMsJ/final-paired)

The 30 R4 first-round issues and five R5 delivery items have verified closeouts. The release-specific registers retain mismatches, edition differences, runner errors and the selected denominators. [Cross-release architecture](../../../ARCHITECTURE.md#11-r5-endpoints-over-the-shared-terminology-engine)

**2026-11-17 · Verified baseline.** The first broader official run passed 773 of 1,514 cases. Examples include version 37/208 and sct-ecl 45/233. Q2 records the subsequent broad run and its six validation regressions. For version controls and runner constraints see [official QA](../ECOSYSTEM-QA.md).

## In progress




## Integrated replay register

All runs below use the 15 R4 client chains, serial client sessions and default strict comparison. The [replay instructions](../REPLAY.md) locate the transcripts and build list. [Replay manifest](../../../config/replay.t1.local.json) pins edition artifacts including 21 SNOMED releases. Keep the exact effective manifest with each run, alongside the executable digest, report and per-call ledger. Optional flags are separate runs. Compare transitions by transcript ID in both directions before closing an item.

| Run | Date (UTC) | Release SHA-256 | Strict | Mismatch | Tolerated | No body | Skipped | Newly strict | Lost strict | Flags | Evidence |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |
| R1 | 2026-11-17 | 722e8a107f3791fdff7668627641a5fc565b696f3eba562976531804eb0eb6c8 | 2642 | 837 | 0 | 55 | 207 | — | — | none | [Baseline](../PUBLISHER-ADJUDICATION.md), ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-triaged |
| R2 | 2026-11-17 | 91da562badde22b7a7d6e50a040630db687e67ad6667a7e1f4ed46de1adbed38 | 2743 | 736 | 0 | 55 | 207 | 101 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-goal-second |
| R3 | 2026-11-17 | b73e58dce847b765f58a6be1775e11a9f9b0e05317b0abff753ea35078c66a07 | 2750 | 729 | 0 | 55 | 207 | 7 | 0 | none | [Results](../REPLAY.md#integrated-follow-up), ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R3 |
| R4 | 2026-11-17 | 0e7814c9fae94ac4c355b43be6b94ca05669a047ca208aa743b6586f024a1e73 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R4 |
| R5 | 2026-11-17 | d17c8141044be46515d337702e18061cf3a4dd7f50907f5311bd48d3238e4942 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R5, UCUM checked against pinned FHIRsmith |
| R6 | 2026-11-17 | b303d776f501e1b56b4597f65168e1f23baaf10841a1cf64edf36611738f28d6 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R6, includes typed definition and designation language changes |
| R7 | 2026-11-17 | dadc16b91ca21a4c6fa9533124cd142f90992de1b70fded1567e48d054cd33f0 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R7, includes version selection and source extension projection |
| R8 | 2026-11-17 | 6df3ced717e3d1104d85ef8e1b2c4012eb9aaa805ea22b19cd34b4c8cd28edc4 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R8, includes supplement concept extensions |
| R9 | 2026-11-17 | 76a6715c0305a6619d15edab9e19a9304c69e5125d7a73c2b29e391577583f45 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R9, includes separate errors for absent and mismatched supplements |
| R10 | 2026-11-17 | 90ab1f5e13bbf6868ae54c73d2a07d77e238f56a29078008f53df07456ef7783 | 2750 | 729 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R10 |
| R11 | 2026-11-17 | 0096c6ea8033355f17fb3274ba042087325546ce163b93192f3c680c49706091 | 2750 | 729 | 0 | 55 | 207 | 1 | 1 | none | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-tracking-R11, EU #29 gained and German #731 regressed |
| R12 | 2026-11-17 | e327289fee54740c43123d26c3b55fb33b6a92481740543ec2156e4044258323 | 2751 | 728 | 0 | 55 | 207 | 1 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-01, recovered German #731 |
| R13 | 2026-11-17 | d07bdacd2d87564f4b955c19fc9411f0e695828e265ed6a280211d8affbbb0eb | 2751 | 728 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-02, deep SNOMED page failed the separate HTTP acceptance check |
| R14 | 2026-11-17 | 72dc2eda87279f365206611e8c8d1b1a16043ddd19f171153f09b796d4b99672 | 2751 | 728 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-03, full HTTP acceptance passed including the deep SNOMED page |
| R15 | 2026-11-17 | e4574de1b97fcb1baf4d0851643d411ec1dd28ef7ee82934a3edba80922fa058 | 2753 | 726 | 0 | 55 | 207 | 2 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-04, equivalent redundant issue paths account for both gains; full HTTP acceptance passed |
| R16 | 2026-11-17 | 721c683b0d7704a6bc5d9f4285c5a93689524c2ad2c2132f87308e0525797f41 | 2753 | 726 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-05, full HTTP acceptance; official selected suites 254 passes and 3 runner errors |
| R17 | 2026-11-17 | 48d48dbc2d309d86ee28d538cad09d8b0e9833be82721aa0b8056751f8a9d008 | 2773 | 706 | 0 | 55 | 207 | 20 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-06, 19 corrected diagnostic order and one unrelated membership warning |
| R18 | 2026-11-17 | 05b68397ec365d41e9a5f67e403202305464876b6710233341cf6009aadd0d0b | 2773 | 706 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-07, corrected native display and language diagnostics; historical strict verdicts unchanged |
| R19 | 2026-11-17 | 05b68397ec365d41e9a5f67e403202305464876b6710233341cf6009aadd0d0b | 2773 | 706 | 0 | 55 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-08, added ATC 2025 alongside 2026 |
| R20 | 2026-11-17 | 05b68397ec365d41e9a5f67e403202305464876b6710233341cf6009aadd0d0b | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-09, recovered 40 original metadata bodies; 3,519 comparable; all prior verdicts retained |
| R21 | 2026-11-17 | 05b68397ec365d41e9a5f67e403202305464876b6710233341cf6009aadd0d0b | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-10, added verified LOINC 2.81 without changing the default release |
| R22 | 2026-11-17 | 05b68397ec365d41e9a5f67e403202305464876b6710233341cf6009aadd0d0b | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-11, US March 2025 and CDCREC 1.3 installed; direct page, lookup and validation passed for all 21 SNOMED editions |
| R23 | 2026-11-17 | fc470c95499359a9be559c8c24194ef9441c59be12a29cbb6fd3bd3cf4a0da39 | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-12, indexed REST identities, expansion provenance and hierarchy; all 746 mismatch classifications supported |
| R24 | 2026-11-17 | ea86d98b4ceb6a3f7eda407d9b3b7eaad2cf8b87f536604f4be3b38993677d4f | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-13, sparse lookup provenance and session-private native edition resource resolution |
| R25 | 2026-11-18 | a76e7b3238cf69a12a0eaee735a29f1f6127d60419458829a6043fe1bcef689b | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/disk-integration-14, final formatted release; HTTP acceptance and all 92 Rust tests passed |
| R26 | 2026-11-18 | 8ba699b193fc277834974e4e1dafec0660fc0e8584f3b595b4e36b9c03e6149c | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/final-integrated-r4, dual-release binary, zero per-call verdict or status changes |
| R27 | 2026-11-18 | 86f91741c5b51c74b18e3271bbefafc1db9e6fff1e6276ca205df7008e6d4239 | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/stored-groups-replay-r4, repaired stored hierarchy and R5 scalar validation |
| R28 | 2026-11-18 | 65aaa16aebd2c421109b1635f6025c33cec0d999f43df6d2a468c62b4100e39e | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/perf-integrated-replay-r4, zero per-call verdicts, statuses, or normalized response digests changed; three CPT-involving validations retained identical candidate bodies |
| R29 | 2026-11-18 | 4b0b0f6ce7afc427b5f1c4b3d9a89046d7c00857b38e23ad06eef43ff7344a5a | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/translate-qa-01/publisher-r4, no HTTP or verdict transitions, 40 responses gained only ConceptMap capability advertisements |
| R30 | 2026-11-18 | d68f0b9a090d8e3468bb346871a687aec59ae5ab5d84ae0b622aef53bb4b94c2 | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/translate-qa-02/publisher-r4, zero per-call HTTP status, verdict, or normalized response changes after session-map isolation fix |
| R31 | 2026-11-18 | bfa5c259413cf802e6a5b8a8e98062cf0d0dab949f4a54e2c4f759ff00ce6797 | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/procedural-qa-final/publisher-r4, zero verdict or status changes. All 17 changed responses declared updated terminology capabilities |
| R32 | 2026-11-18 | d30e67011490ddfaacdedb56a3d09b0db12430a0e3e2ed89d1bce801052a850d | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/publisher-r4, no HTTP, verdict or normalized body changes |
| R33 | 2026-11-18 | dc8b0b3482e6a632428b361d524f840efe477747592cc8663ed2e4675d0a6405 | 2773 | 746 | 0 | 15 | 207 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-verified/publisher-r4, all normalized bodies and verdicts preserved |

R21–R24 and Q13–Q16 used the local November 17 calendar date after midnight UTC on November 18. Issue history timestamps use UTC throughout. All raw run evidence is stored on the local persistent filesystem. See [the run storage instructions](../../../AGENTS.md).

## Official suite history

The 39-suite profile uses Java 7.0.5, ecosystem fixtures 1.9.3 and identical selected cases. New/lost passes compare the same named case and occurrence across runs. Capture the runner result independently from historical Publisher comparisons.

| Run | Date (UTC) | Profile | Pass | Fail | Runner error | Skip | Newly passing | Lost passes | Evidence |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Q1 | 2026-11-17 | broad-39 | 773 | 728 | 13 | 2 | — | — | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-goal-wide |
| Q2 | 2026-11-17 | broad-39 | 1098 | 403 | 13 | 2 | 331 | 6 | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-track-wide2, executable 5d0a36893b72040d44aaef3d945d6c09dbecbc98db7e2aab14899eb981fa7759 |
| Q3 | 2026-11-17 | broad-39 | 1113 | 388 | 13 | 2 | 15 | 0 | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-track-wide3, executable 27d8bcab9f9b0cdf221d8fb9f9df6ee6127505f12a13dd6279cba2ee8669a0ef |
| Q4 | 2026-11-17 | broad-39 | 1135 | 366 | 13 | 2 | 22 | 0 | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-overload-wide-official |
| Q5 | 2026-11-17 | broad-39 | 1195 | 306 | 13 | 2 | 73 | 13 | ../.agent-scratch/fhirsmith-next/runs/archive-2026-11-17/fsnext-generic-wide-official, 13 ECL expression membership regressions |
| Q6 | 2026-11-17 | broad-39 | 1398 | 103 | 13 | 2 | 203 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-01, all 233 ECL cases passed |
| Q7 | 2026-11-17 | broad-39 | 1470 | 31 | 13 | 2 | 72 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-02, comparison failures in metadata (1), tx.fhir.org (18) and bugs (12) |
| Q8 | 2026-11-17 | broad-39 | 1473 | 28 | 13 | 2 | 3 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-03, loaded CPT, NDC fragment, CDCREC 1.2 and VSAC resources |
| Q9 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 1 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-04, both metadata cases pass |
| Q10 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-05, full 39-suite check after diagnostic changes |
| Q11 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-06, current native display and language diagnostics |
| Q12 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-07, with ATC 2025 installed |
| Q13 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-08, with LOINC 2.81, 2.82 and 2.83 installed |
| Q14 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-09, includes all four US releases; changed SNOMED error lists the new release |
| Q15 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-10, same named case outcomes after expansion and search fixes |
| Q16 | 2026-11-17 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-11, 254/254 selected dispatches also passed separately |
| Q17 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/disk-wide-12, final formatted release; all 40 nonpassing Java cases retain named causes |
| Q18 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/cross-release-official-01/r4, raw Java HTTP captured and all case outcomes compared |
| Q19 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/cross-release-official-02/r4, identical results and diagnostic text for all 1516 occurrences |
| Q20 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/perf-official-01/r4, all 1516 named outcomes retained; only bugs/cpt-1000 diagnostic changed under the current uncapped local CPT policy (1100 members and no limit warning) |
| Q21 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/translate-qa-01/r4, no named outcome or diagnostic transitions, both capability responses advertise translation |
| Q22 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/translate-qa-02/r4, zero named outcome or diagnostic changes and 1572 identical normalized HTTP exchanges |
| Q23 | 2026-11-18 | broad-39 | 1475 | 26 | 13 | 2 | 1 | 0 | ../.agent-scratch/fhirsmith-next/runs/procedural-qa-final/r4, gained hgvs-expand-all. Of 1572 exchanges only HGVS and terminology capabilities changed |
| Q24 | 2026-11-18 | broad-39 | 1475 | 26 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/r4, all 1572 normalized HTTP exchanges and all named case outcomes unchanged |
| Q25 | 2026-11-18 | broad-39 | 1475 | 26 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-verified/r4, only the order of the 68 UCUM mass members changed with the STU3 pin |


## R5 replay register

The medication-administration IG supplied one R5 client chain with 206 calls. All three omitted metadata bodies were recovered from the original Publisher HTML. The strict totals compare the production profile with those original responses. The per-call adjudication includes independent reruns with the historical clinical editions. [R5 adjudication](../../../benchmarks/r5-publisher-adjudication.json)

| Run | Date (UTC) | Release SHA-256 | Strict | Mismatch | Tolerated | No body | Skipped | Newly strict | Lost strict | Flags | Evidence |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |
| R5-1 | 2026-11-18 | 8ba699b193fc277834974e4e1dafec0660fc0e8584f3b595b4e36b9c03e6149c | 170 | 36 | 0 | 0 | 0 | — | — | none | ../.agent-scratch/fhirsmith-next/runs/final-integrated-r5, all 206 returned FHIR bodies |
| R5-2 | 2026-11-18 | 86f91741c5b51c74b18e3271bbefafc1db9e6fff1e6276ca205df7008e6d4239 | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/stored-groups-replay-r5, repaired stored hierarchy and R5 scalar validation |
| R5-3 | 2026-11-18 | 65aaa16aebd2c421109b1635f6025c33cec0d999f43df6d2a468c62b4100e39e | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/perf-integrated-replay-r5, zero per-call verdicts, statuses, or normalized response digests changed; corpus exercised no CPT operations |
| R5-4 | 2026-11-18 | 4b0b0f6ce7afc427b5f1c4b3d9a89046d7c00857b38e23ad06eef43ff7344a5a | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/translate-qa-01/publisher-r5, no HTTP or verdict transitions, three responses gained only ConceptMap capability advertisements |
| R5-5 | 2026-11-18 | d68f0b9a090d8e3468bb346871a687aec59ae5ab5d84ae0b622aef53bb4b94c2 | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/translate-qa-02/publisher-r5, zero per-call HTTP status, verdict, or normalized response changes after session-map isolation fix |
| R5-6 | 2026-11-18 | bfa5c259413cf802e6a5b8a8e98062cf0d0dab949f4a54e2c4f759ff00ce6797 | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/procedural-qa-final/publisher-r5, zero verdict or status changes. One terminology capabilities response changed |
| R5-7 | 2026-11-18 | d30e67011490ddfaacdedb56a3d09b0db12430a0e3e2ed89d1bce801052a850d | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/publisher-r5, no HTTP, verdict or normalized body changes |
| R5-8 | 2026-11-18 | dc8b0b3482e6a632428b361d524f840efe477747592cc8663ed2e4675d0a6405 | 170 | 36 | 0 | 0 | 0 | 0 | 0 | none | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-verified/publisher-r5, all normalized bodies and verdicts preserved |

## R5 official suite history

| Run | Date (UTC) | Profile | Pass | Fail | Runner error | Skip | Newly passing | Lost passes | Evidence |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Q5-1 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | — | — | ../.agent-scratch/fhirsmith-next/runs/cross-release-official-01/r5, native R5 wire captures and per-case outcomes |
| Q5-2 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/cross-release-official-02/r5, identical results and diagnostic text for all 1516 occurrences |
| Q5-3 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/perf-official-01/r5, all 1516 named outcomes retained; only bugs/cpt-1000 diagnostic changed under the current uncapped local CPT policy (1100 members and no limit warning) |
| Q5-4 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/translate-qa-01/r5, no named outcome or diagnostic transitions, both capability responses advertise translation |
| Q5-5 | 2026-11-18 | broad-39 | 1474 | 27 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/translate-qa-02/r5, zero named outcome or diagnostic changes and 1572 identical normalized HTTP exchanges |
| Q5-6 | 2026-11-18 | broad-39 | 1475 | 26 | 13 | 2 | 1 | 0 | ../.agent-scratch/fhirsmith-next/runs/procedural-qa-final/r5, gained hgvs-expand-all. Of 1572 exchanges only HGVS and terminology capabilities changed |
| Q5-7 | 2026-11-18 | broad-39 | 1476 | 25 | 13 | 2 | 1 | 0 | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/r5, gained UCUM/expand-ucum-canonical. Only this exchange changed |
| Q5-8 | 2026-11-18 | broad-39 | 1476 | 25 | 13 | 2 | 0 | 0 | ../.agent-scratch/fhirsmith-next/runs/correctness-handoff-verified/r5, all verdicts retained with STU3 source order |

## Closed

- [x] **TX-055 · Execute unseen compound terminology queries efficiently**
  - **Next check** · Query execution · Compare membership probes, sorted intersections and compressed sets on fresh anonymous expressions. Vary selectivity, requested result and reachable graph fan-out. [Experiments and controls](../IMPLEMENTATION-PLAN.md#priority-experiments-for-hard-terminology-queries)
  - **Close when** · Identify the measured crossover on independent, correct results, then verify the selected execution strategy through HTTP at 50 clients and on the Publisher traces.
  - **2026-11-18 · Experiments running.** The full workload comparison covers all 20 Round 0 families and both Publisher splits. A separate per-request trace will measure which families execute each operation. [Current evidence](../COMPOUND-QUERY-EXPERIMENTS.md)
  - **2026-11-18 · First workload census.** The combined build preserved all 28,697 distinct Round 0 answers and all 3,948 executed Publisher answers. Only EX02, EX05 and EX08 reached the new operators on Round 0. Both HL7 releases kept all 1,516 verdicts and all 1,572 ordered HTTP responses. The separate concrete-value repair landed in `1f34d5c`. [Operator choices and coverage](../COMPOUND-QUERY-EXPERIMENTS.md)
  - **2026-11-18 · Closed.** Baseline and prototype each beat all 20 published TermBox p95 targets. Three families used the new operators and all three improved at 50 clients. Zero of 3,948 executed Publisher requests used them. Both workload replays preserved every normalized answer. TX-056 and TX-057 track separate integration and Publisher experiments. [Full 20-family scorecard, IG cohorts and operator choices](../COMPOUND-QUERY-EXPERIMENTS.md) · [Local run](../../../../.agent-scratch/fhirsmith-next/runs/tx055-integration)

- [x] **TX-050 · Integrate and remeasure the corrected architecture**
  - **Next check** · Integration · Promote the checksum-verified combined prototype into the working server, then replay the published workload and Publisher cohorts on the corrected executable.
  - **Close when** · Report new p95 by family against published TermBox targets with the raw and semantic evidence, including any regression and changes of plan.
  - **2026-11-18 · Verified on the selected executable.** Rust p95 was below the published TermBox p95 in 20/20 cases over 6,866,661 requests. The 1,984 distinct source-adjudicated inputs, 1,008 captured mixed requests and 284 fixed workload calls passed. The registered R5 Publisher p95 loss remains under TX-053. [Full scorecard and distributed evidence](../IMPLEMENTATION-PLAN.md#round-0-scorecard)
  - **2026-11-18 · Expanded catalog.** A per-type index plus canonical supplement lookup reduced full-mirror missing-supplement p95 from 12.37 to 0.47 ms in the initial 12-sample HTTP screen. The final matrix used the selected executable 2644ba807a30. The repair-only timing run was superseded. [Current results](../IMPLEMENTATION-PLAN.md#catalog-index-selection)
  - **2026-11-18 · Integrated.** Verified the base and output hashes of all 15 files in the selected combined patch. The ordinary server now uses that architecture.

- [x] **TX-049 · Unify search rules for native and generic resources**
  - **Next check** · Search · Retain provider-specific storage, move tokenization and scoring to a shared matcher, fix leading-zero SNOMED queries and retain declared list order. Exercise installed, inline and disk-backed supplement paths.
  - **Close when** · Indexed and fallback SNOMED recover the source memberships, generic requests recover the reference membership and ordering, and existing tests and Publisher replays have their changes adjudicated.
  - **2026-11-18 · Search probes passed.** The seven generic cases pass in all 42 R4/R5 and content configurations. Both native index paths recover all 265 and 71 leading-zero members with direct-offset paging. A property-filtered search tests ranking and disk-backed supplements.


- [x] **TX-052 · Adjudicate the full mirror on official and Publisher workloads**
  - **Next check** · Release verification · Run both R4/R5 entry points against pinned FHIRsmith on the same sources. Preserve the case verdicts, matched responses and reasons for differing statuses, codes, displays and totals. Repeat on the repaired release.
  - **2026-11-18 · Verified repairs.** Both corrected Publisher calls were observed on the integrated binary. Every other normalized Rust response, all original skips, and all 3,032 official case verdicts and diagnostics were preserved. The 491 remaining direct FHIRsmith differences are unchanged since they were labelled (a hash check on transcript and answers; the labels are script-written and are not matches).
  - **2026-11-18 · Found two new defects.** The direct IG comparison found a missing geography provider read and a stale English supplement display. Both have regression tests. All 59 differing validation decisions have source-level explanations. Run the final two-release replays and paired comparisons. [Implementation log](../IMPLEMENTATION-PLAN.md)


- [x] **TX-051 · Publish VSAC updates from a separate adapter**
  - **Next check** · Package ingestion · Import NLM FHIR results or a FHIRsmith SQLite mirror into an immutable package directory consumable through the existing manifest. Verify selected history, default and explicit business versions, repeatability and recovery from interrupted imports. Keep the Round 0 package pinned for that benchmark.
  - **2026-11-18 · Live import and serving.** Authenticated NLM import retrieved 54 versions for ten canonicals. CommonLOINCLabCodes returned 18,566 rows on explicit 20241009, and 18,562 on explicit or default 20260403. The full mirror produced 40,267 versioned resources. [Implementation and reproduction](../IMPLEMENTATION-PLAN.md)
  - **2026-11-18 · Source scope.** Both Round 0 manifests load `us.nlm.vsac#0.24.0`. Production FHIRsmith uses `internal:vsac`. A local copy of that provider’s mirror has 40,267 versions across 18,176 canonicals. Four of ten benchmark definitions have changed in the mirror. This requires a separate dataset for production parity. [NLM VSAC](https://vsac.nlm.nih.gov) · [Published benchmark configuration](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/servers/fhirsmith/library.yml#L16)


- [x] **TX-048 · Score adjudicated Round 0 answers from pinned terminology**
  - **Next check** · Benchmark scoring · Replay EX02, EX04, EX05, CM01 and CM02 against edition-bound expectations. Preserve raw upstream checks, expose semantic verdicts on ordinary reports, and reject mutations.
  - **Close when** · All 1,984 disputed-family inputs receive an evidence-qualified verdict; a wrong answer or stale manifest cannot pass through an exception.
  - **2026-11-18 · Verified.** All 1,984 final-release responses passed, including every ordered VSAC page, and all six mutation test groups passed. Rebuilding expectations from pinned sources reproduced the exact bytes.
  - **2026-11-18 · Scope updated.** The first 116-case VSAC replay found positive pages that differ between the old prototype and the independent worker. Check each discrepancy against the corrected binary, list ordering, source names and designations. The justified empty result accounts for only one of those 116 requests. All 47 discrepancies occurred on explicitly listed SNOMED sets. Independent reconstruction of the 50 filtered SNOMED case answers matched the reference on all 50.


- [x] **TX-042 · Broad native text searches still rank candidates repeatedly under load**
  - **Next check** · Native search · compare EX03 by search term and index configuration, then measure a bounded cache of native ranked IDs for repeated queries. Keep private terminology, active supplements and display projection request-scoped.
  - **Close when** · Verify the selected change against membership, language, exact totals and direct boundary pages. Report cold misses, warm hits, retained memory, and 50-client capacity separately on the same edition.
  - **2026-11-18 · Reproduced.** The frozen International 20260701 deployment took 15.33 s p95 on EX03 at 50 clients. On the integrated binary the matching word index took 203 ms p95 at 50 clients, with observable ranking and membership changes. For EX07, all 44 paired HTTP responses agreed, including mixed SNOMED, LOINC and RxNorm boundary windows. [External matrix](../TX-BENCHMARK.md) · [Mixed-provider controls](../VSAC-INDEX-PERFORMANCE.md#ex07-inline-multi-system-text-diagnostic)
  - **2026-11-18 · Load retest.** Frozen `d30e6701` served 3.05 requests/s at 50 clients on fallback search with nine HTTP failures among 146 requests. The same executable with the word sidecar served 231.0 requests/s, zero HTTP failures in 7,015 requests. TX-047 verified complete membership independently. [Per-arm samples](../../../../.agent-scratch/fhirsmith-next/runs/correctness-handoff-integrated/ex03-final/report.json)
  - **2026-11-18 · Verified.** The fallback shares complete unrestricted native rankings with a 4 MiB, 64-entry limit per immutable edition. Six controlled queries retained 509,124 bytes of IDs before overhead. Repeated 100-row `a` pages took 7.53 ms median after a 2,859 ms miss. Full membership and direct-offset pages matched the uncached arm. At 50 clients the fallback reached 14.42 requests/s with zero HTTP or assertion failures, and the indexed arm reached 289.22 requests/s with zero failures. [Timing, failure counts and cache limits](../BENCHMARKS.md#correctness-handoff-performance-retest) · [Full-page controls](../../../../.agent-scratch/fhirsmith-next/runs/sct-text-membership/cache-verification.json)

- [x] **TX-047 · Make SNOMED text membership independent of the word index**
  - **Next check** · Native search · compare every direct-offset page on the same edition, inspect mismatching descriptions and isolate ranking from set membership.
  - **Close when** · Both paths return the verified membership and totals without duplicates. TX-042 tracks the separate concurrency target.
  - **2026-11-18 · Verified.** The active description “Folie à deux” for 61831009 requires accent folding before testing candidate membership. Complete direct-offset pages matched the source oracle for all 8,263 `a` results and matched both execution paths for 4,042 `infection` and 964 `diabetes` results. All three probes had unique members, exact totals and empty terminal pages. Relevance order remains provider-specific. [Membership and timing evidence](../../../../.agent-scratch/fhirsmith-next/runs/sct-text-membership/comparison.json)

- [x] **TX-046 · Reconcile UCUM canonical mass expansion membership**
  - **Next check** · UCUM · trace the 32 fixture-only and two local-only codes to enumerable source data and validate the predicate on explicit codes.
  - **Close when** · Exercise both directions of the member difference against independent source data and the official fixture.
  - **2026-11-18 · Verified.** The clinical profile uses a digest-pinned copy of HL7’s published STU3 common-unit vocabulary for canonical-filter iteration. All eight canonical filter probes matched STU3 source order and live membership on both releases. All 68 mass identities match the fixture and live R5, including all 32 formerly absent locally. Both local-only codes still validate as mass when named explicitly. Whole-system enumeration on R5 continues to use its 5.0.0 common ValueSet. Each release passed all 20 executed official UCUM cases, with one skip. [Source and HTTP captures](../../../../.agent-scratch/fhirsmith-next/runs/ucum-stu3-integrated)

- [x] **TX-045 · Resolve formal URI selectors for expansion properties**
  - **Next check** · Expansion · test typed projection on mixed systems and request-supplied supplements.
  - **Close when** · A formal URI selects its bound facts across R5 wire controls, preserving existing short-code and wildcard behavior.
  - **2026-11-18 · Verified.** Both releases retain the typed value under its own URI for a base property, a second system and an activated supplement sharing the same short code. Nested stored imports preserve the member’s own property declaration. The stored-expansion control covers abstract headings, typed false, filtered declarations and count zero. [HTTP tests](../../../tests/r5_expand_wire.py)

- [x] **TX-044 · Finish FHIRsmith’s internal terminology provider inventory**
  - **Next check** · Providers · exercise the bundled ISO country/currency, UN M49, USPS and HGVS providers, including private overlays, raw offsets and unavailable reference validation.
  - **Close when** · Both release endpoints pass finite-table source controls and the HGVS open-domain fixture, with all changed replay and official-suite outcomes accounted for.
  - **2026-11-18 · Verified.** Both endpoints matched the full pinned inventories for 815 ISO country codes, 270 M49 areas, 182 currencies and 62 USPS codes. A mixed expansion crossed provider boundaries by direct offset and honored a private designation. Mixed batches returned ordered decisions and reused duplicate HGVS reference lookups. On frozen release `bfa5c259`, HGVS whole-system expansion gained the only official case transition per release. All 132 Rust tests passed. The 600-request local mixed paging check had zero HTTP or content errors. [Provider contracts and timings](../../edition-providers.md#internal-provider-inventory) · [Targeted results](../../../../.agent-scratch/fhirsmith-next/runs/procedural-inventory) · [Full corpus comparison](../../../../.agent-scratch/fhirsmith-next/runs/procedural-qa-final)

- [x] **TX-043 · Implement R4 and R5 ConceptMap translation**
  - **Next check** · Terminology engine · verify explicit, private and native maps, directed matches, no-map results, version and scope selection, and dependency handling.
  - **Close when** · Both translation preflights execute, the individual outcomes are compared with authored package targets and the installed SNOMED refset, and throughput is reported with failure counts.
  - **2026-11-18 · Verified.** Frozen binary `d68f0b9a` passed both preflights. The complete CM01 and CM02 pools matched all 658 independent source decisions, codes, systems and equivalences, including twelve valid negatives. All six published timing cells completed with zero HTTP errors. All 125 Rust tests passed, including edition rebinding, four native maps in both directions, private session shadowing, R5 mapping properties and delegation controls. R30/Q22 and R5-5/Q5-5 record the final regression runs. [Benchmark and timed assertion failures](../TX-BENCHMARK.md#conceptmap-retest) · [R5 package wire controls](../../../../.agent-scratch/fhirsmith-next/runs/translate-release/real-wire.json)

- [x] **TX-041 · Resource search rejects summary projections in the external FS01 pool**
  - **Next check** · HTTP releases · implement release-aware summary elements for the supported resource types and preserve mandatory fields, modifier semantics and the SUBSETTED tag. Exercise both pinned core definitions and pagination.
  - **Close when** · All 400 FS01 summary requests can return correctly projected search results on the installed corpus. Full and count-only searches retain their existing semantics.
  - **2026-11-18 · Reproduced.** The published preflight passes. Four hundred of 1,800 pool entries request `_summary=true`; the current router accepts only `_summary=count`. [Benchmark](../TX-BENCHMARK.md)
  - **2026-11-18 · Verified.** The revised R4 FS01 pool returned 1,800/1,800 HTTP 200 responses and passed all 3,600 assertions. Across 133,760 timed requests at 1, 10 and 50 clients it recorded zero HTTP or assertion failures. All eight distinct summary queries passed field-by-field comparison against full results and the pinned core definition (360 page entries). R4/R5 request tests cover summary metadata, paging, full instance reads, and false/count behavior. [Benchmark and failure counts](../TX-BENCHMARK.md#focused-fs01-retest) · [Projection controls](../../../../.agent-scratch/fhirsmith-next/runs/summary-fix/projected-rows.json)

- [x] **TX-040 · Independent concurrency benchmark and reproducible comparison gate**
  - **Next check** · Integration · run the Health Samurai cases with original checks, document data gaps and exercise the same-runner base/head gate.
  - **Close when** · Report every test and VU denominator alongside failures and editions. Verify the generated-data gate locally and distinguish the archived binary in each result.
  - **2026-11-18 · Verified.** The frozen baseline completed 54 timed cells and 970,811 iterations, with 18 passing preflights and two unavailable translations. Full-pool diagnostics retain HTTP failures and empty results. The local paired and same-binary CI controls passed. [External evidence](../TX-BENCHMARK.md) · [All cells](../../../benchmarks/tx-benchmark.json) · [Paired gate](../../../benchmarks/point-pr-sample.json)

- [x] **TX-037 · Native point operations repeatedly open editions and scan closure postings**
  - **Next check** · Native providers · measure staged point costs, validate reusable readers and closure probes, and compare queue behavior under mixed load.
  - **Close when** · Keep-alive comparisons retain answers at 1, 10 and 50 clients. Independent controls prove cancellation and filter isolation.
  - **2026-11-18 · Verified.** Exclusive reader checkout, a bounded shared predicate cache and indexed closure probes retain cancellation and overlay isolation. Keep-alive tests verified ordered bodies at 1, 10 and 50 clients. [Point results](../POINT-PERFORMANCE.md)

- [x] **TX-038 · Belgian SNOMED batch repeatedly scans its outer Parameters**
  - **Next check** · Execution · profile the original 301 entries, bind shared envelope values once and compare complete ordered responses.
  - **Close when** · Paired timings and instruction profiles explain the change and batch/single regressions pass.
  - **2026-11-18 · Verified.** The original 301-entry run performed one physical edition open. Binding outer defaults once removed repeated parameter scans. The paired median fell from 29.48 to 15.38 ms and all 72 ordered responses matched. [Profiles and controls](../BENCHMARKS.md#belgian-batch-profile-and-binding-change)

- [x] **TX-039 · Constrained text search and installed extensional paging can repeat work outside the page**
  - **Next check** · Composition · exercise selective native text filters and large EX04 ValueSets with direct offsets, variant editions and overlays.
  - **Close when** · Compare complete ordered outputs and totals with the original implementation, document measured costs and bound retained indexes.
  - **2026-11-18 · Verified.** Compressed SNOMED hierarchy pages matched the compiled oracle. Large installed EX04 ValueSets preserved ordered pages with edition and private-overlay controls. All 44 EX07 responses matched across both binaries, including cross-system offsets. [Native search and paging](../BENCHMARKS.md) · [EX04 and EX07](../VSAC-INDEX-PERFORMANCE.md)

- [x] **TX-036 · Stored expansion hierarchy and typed R5 expansion parameters**
  - **Next check** · Integration · replay the 15 wire regressions and exercise nested headings, mixed-system editions and malformed FHIR JSON primitives.
  - **Close when** · All 15 pass on the release binary and the shared engine and release-specific controls pass.
  - **2026-11-18 · Reproduced.** The previous release failed six of 15 assertions in the [wire suite](../../../tests/r5_expand_wire.md).
  - **2026-11-18 · Fixed.** All 15 original wire assertions and all 102 Rust tests pass. Both Publisher replays retained every HTTP status and comparison outcome. All 3,032 official case occurrences retained their previous outcomes and diagnostics. [Before and after bodies](../../../../.agent-scratch/fhirsmith-next/runs/r5-wire-repair-01) · [Official comparisons](../../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-02)

- [x] **TX-031 · Extract release-specific resource and operation codecs**
  - **Next check** · Release codecs · inventory R4/R5 operation definitions and extract the paired stored-expansion decoder and page renderer on R4.
  - **Close when** · R4 golden responses and replay verdicts hold, with typed property, designation, issue and nested Parameters fixtures exercising the common boundary.
  - **2026-11-18 · Verified.** All 100 Rust tests passed with the data-dependent tests enabled. All 3,741 R4 Publisher verdicts and 1,516 official case outcomes held. Stored properties, primitive metadata, subproperties and typed lookup rendering use shared release codecs. [Codec controls](../../r4-r5-operations.md)

- [x] **TX-032 · Bind endpoints, discovery, core packages and client caches by FHIR release**
  - **Next check** · Transport · mount both R5 paths on the shared router and bind endpoint-aware public URLs and catalog views.
  - **Close when** · R4/R5 metadata, read/search and links round-trip, same-canonical core resources resolve by release, and alias, restart and cross-release session tests pass.
  - **2026-11-18 · Verified.** The final binary served both release bases and both Publisher aliases, negotiated media versions, resolved the two real core packages and retained four isolated mutable/sealed caches across restart. [Endpoint controls](../../../../.agent-scratch/fhirsmith-next/runs/final-dual-checks/frozen-bindings.log)

- [x] **TX-033 · Serve R5 expansion on the existing composition and paging engine**
  - **Next check** · Composition · pass an R5 mixed-provider ValueSet and stored expansion through the shared selection plan.
  - **Close when** · R5 native expansion properties, deep offsets, nested containment, filter provenance and count-only responses pass raw wire and paired semantic checks.
  - **2026-11-18 · Verified.** Raw R5 Java traffic carries native declarations and typed row properties. Both releases passed cold direct-offset, count-only and past-end checks on the five procedural and two SQLite systems. ICD-11 returned the pinned first 1,000 members and typed facts, with separate deep plain-code controls. [Official wire](../ECOSYSTEM-QA.md) · [Procedural requests and responses](../../../../.agent-scratch/fhirsmith-next/runs/final-dual-checks/frozen-procedural)

- [x] **TX-034 · Serve R5 lookup, validation, subsumption and batch operations**
  - **Next check** · Release codecs · implement operation-definition differences at the codec and parameter-policy boundary.
  - **Close when** · Type and instance calls, typed supplement facts, both batch routes and per-entry failures pass R5 wire checks and same-session single controls.
  - **2026-11-18 · Verified.** Lookup, both single and both batch validations, nested errors and subsumption passed their native wire checks. Eleven single/batch pairs per endpoint exercise provider membership and entry order. Official version cases passed 208/208 on each release. [Case matrix](../../r4-r5-operations.md) · [Procedural and mixed-provider controls](../../../tools/check_procedural.py)

- [x] **TX-035 · Verify both releases with real Publisher calls, official fixtures and performance controls**
  - **Next check** · Integration · extract the 206 R5 records and make capture, adjudication and official runner invocation release-aware.
  - **Close when** · Separate R4/R5 reports retain every denominator and cause, R4 regressions are adjudicated, and paired paging, supplement and batch measurements verify shared execution costs.
  - **2026-11-18 · Verified.** R4 retained all R25/Q17 outcomes. All 206 R5 Publisher calls and every official comparison failure and runner error have individual dispositions. Final paired measurements checked the same ordered answers and typed values on both endpoints. [Per-call evidence](../../../benchmarks/r5-publisher-adjudication.json) · [Official evidence](../../../benchmarks/r5-official-cases.json) · [Paired performance](../BENCHMARKS.md#paired-r4-and-r5-execution-and-hydration)

- [x] **TX-030 · Lookup omits active supplements on sparse generic codes**
  - **Impact.** Lookup on a generic code with no matching supplement row omits the bound layer canonicals. Pinned FHIRsmith names both active layers.
  - **Next check** · Transport · synchronize lookup provenance for global and client-supplied layers and verify private scope.
  - **Close when** · Sparse and populated lookup results agree with the pinned worker on the identified supplements and pass batch and session controls.
  - **2026-11-17 · Fixed and verified, R24.** Generic sparse lookup now reports the same two active layers as pinned FHIRsmith, even when neither contributes a property for that code. Integer and Coding properties retained their wire types, four batch entries equalled their individual calls, and anonymous and sealed session controls passed. See ../.agent-scratch/fhirsmith-next/runs/supplement-properties.

- [x] **TX-012 · Search entries must resolve through their emitted fullUrl**
  - **Next check** · Integrating reviewer · verify fullUrl, _id, instance lookup, page navigation and search cost across installed editions and client overlays.
  - **Close when** · Each instance is readable at its own address, including behind a configured external base, and page contents match the unpaged slice.
  - **2026-11-17 · Verified.** R14 followed three emitted instance URLs over HTTP and verified forward, backward, first, last and self navigation. The configured external-base routing test passed (cargo test --locked external_mount_search_links_and_instances_round_trip).
  - **2026-11-17 · Reopened.** CDCREC 1.2 and 1.3 share a source ID. Before the fix, both search results resolved to 1.3. The same defect sent ATC 2026 instance operations to 2025. Four edition-specific HTTP controls now pass. The integrated replay and search cost checks are in progress.
  - **2026-11-17 · Fixed and verified, R24.** All four CDCREC/ATC entries now support distinct fullUrl, exact _id and correctly bound instance lookup. LOINC complete/fragment session overlays override the matching native edition in canonical resolution, search and instance operations. Empty and metadata-only sessions retain the installed release. On 10,000 synthetic ValueSets, indexed ID reads had a 0.30 ms median. Count-only search hydrates zero resources. [Measurements](../../../benchmarks/search-identity.json) · [Native overlay HTTP controls](../../../../.agent-scratch/fhirsmith-next/runs/resource-ids/native-overlay-wire.json)

- [x] **TX-029 · Equal parent codes in different systems break stored expansion hierarchy**
  - **Impact.** When two systems both use parent code p, the first system's child is incorrectly promoted to a root.
  - **Next check** · Composition · verify preserved parentage with repeated code strings across systems and editions.
  - **Close when** · A full nested response preserves the correct parent for each occurrence and flat paging returns the expected ordered rows.
  - **2026-11-17 · Reproduced.** See ../.agent-scratch/fhirsmith-next/runs/round-one-read-audit.
  - **2026-11-17 · Fixed and verified.** Four parent occurrences survived intact across systems and versions, including a repeated parent in one version. Flat paging, the release HTTP suite and the R23 strict replay passed. See ../.agent-scratch/fhirsmith-next/runs/round-one-read-audit.

- [x] **TX-028 · Filtered expansion loses supplement provenance on empty or unrelated pages**
  - **Impact.** A supplement property selects 1,100 of 1,101 members. The last page and count-only request omit used-supplement.
  - **Next check** · Composition · track the layers that determined membership and verify output at the provider boundary.
  - **Close when** · All tested offsets and count-only agree on the contributing supplement and preserve the ordered members, total and direct-offset performance.
  - **2026-11-17 · Reproduced.** See ../.agent-scratch/fhirsmith-next/runs/round-one-read-audit.
  - **2026-11-17 · Fixed and verified.** Filtered membership now records the contributing layer during selection. Five HTTP pages retained the same used-supplement, including offset 1,100, past end and count-only. The first deep mixed direct page remained under 4 ms at the measured median. See ../.agent-scratch/fhirsmith-next/runs/round-one-read-audit/reverified.log.

- [x] **TX-013 · Edition or catalog drift can change membership and displays**
  - **Next check** · Integrating reviewer · compare each release-specific case against both historical and current releases.
  - **Close when** · Record source digests and exact-version control. Split remaining same-edition failures by behavior. [Edition inventory](../SNOMED-CACHES.md)
  - **2026-11-17 · Paired release controls.** All 229 version-only calls requested the latest release. Replaying 11 session chains while forcing the historical and candidate editions independently reproduced both complete strict answers in all 226 SNOMED/LOINC calls. Three ATC cases require an unavailable 2025 edition. The separate 100 calls with additional changed fields are under TX-027. See ../.agent-scratch/fhirsmith-next/runs/version-choice-audit/verified.json.
  - **2026-11-17 · ATC artifact recovered.** Package fhir.tx.support#1.0.0 supplies genuine ATC 2025. All three outstanding version-only ATC calls matched complete bodies at both releases, completing the 229/229 paired controls. See ../.agent-scratch/fhirsmith-next/runs/atc-2025/verified.json.
  - **2026-11-17 · LOINC artifact recovered.** All 248,426 nonblank source codes and their display/activity fields match the offline conversion. Independent native controls on 2.81 and 2.83 explain eight mixed-edition validations and two separate CodeableConcept projections. Historical execution traces and diagnostic version placement are still visible in strict comparison. [Edition controls](../../edition-providers.md)
  - **2026-11-17 · US March 2025 reconstructed.** The September RF2 Full history reproduced all 23 Snapshot families. All 12 March-profile validations matched the pinned worker, and all validation decisions matched the original recordings. Seven captures selected another active display, one reported a different release, and all twelve contained different diagnostic traces. [Source and HTTP controls](../SNOMED-CACHES.md)
  - **2026-11-17 · Verified edition and catalog differences.** All 229 version-only calls reproduced both strict bodies at their respective releases. All 100 mixed validations now have paired historical/current controls. On each profile, 95 match pinned FHIRsmith and five omit independently verified inactive suggestions. All 661 entries of the six decision-changing batches matched their respective pinned validations on both editions. Installing CDCREC 1.3 also confirmed that the VSAC include still explicitly pins 1.2. [Per-call adjudication](../PUBLISHER-ADJUDICATION.md) · [Edition verification](../../edition-providers.md)

Retain each ID, disposition, dated evidence and reproducer here. Reopen the same ID when an edition, client case or integrated run contradicts its closeout.

- [x] **TX-020 · Some recorded requests lack bodies for a historical comparison**
  - **Next check** · Unassigned · recheck if a complete historical input or response becomes available.
  - **Close when** · Compare recovered R4 records; retain unavailable and other-version records as such in the ledger.
  - **2026-11-17 · Source audit, R20.** Restored 23 CapabilityStatements and 17 TerminologyCapabilities from original HTML by verifying call identity, status, length and stored body hash. All are now compared. Direct inspection of the other 15 confirmed 14 missing response blocks and one HTTP 502 gateway body. The skipped Belgian request also ends mid-string in the original source. [Recovery tool](../../../tools/recover_publisher_metadata.py)
  - **2026-11-18 · Live supplemental reference, R25.** All 15 calls lacking historical FHIR responses matched the full strict comparison against tx-dev.fhir.org R4 (FHIRsmith 1.0.4). Both endpoints returned HTTP 200 on every call, with 14 positive UCUM validations and one negative LOINC ValueSet membership result. A fresh mutable session reproduced the client upload at #736. [Per-call live evidence](../../../benchmarks/publisher-live-reference.json)

- [x] **TX-027 · Validation display or diagnostic can diverge from the pinned worker on the selected release**
  - **Impact.** Among 100 Publisher comparisons with a different top-level version and additional field differences, 74 disagree with pinned FHIRsmith even at the candidate edition. Four more disagree at the candidate edition where the historical artifact is unavailable. A newer release alone cannot explain these differences.
  - **Next check** · Transport and editions · compare CodeableConcept echoes, top-level preferred displays and diagnostic alternatives at pinned editions. Recheck the raw Publisher calls and the broad official suite after each semantic change.
  - **Close when** every same-edition departure has a verified fix or a documented intentional policy with an independent control. Preserve historical version differences in strict comparison.
  - **2026-11-17 · Verified, R18.** Of 100 candidate-edition responses, 95 fully matched the pinned worker and five excluded ten SQL-verified inactive suggestions by policy. Of 80 originally available historical responses, 75 matched fully and five differed on those inactive suggestions. EU #33 was checked separately. [Paired evidence](../PUBLISHER-ADJUDICATION.md#mixed-edition-and-projection-differences)

- [x] **TX-015 · Clients ask for subsumption via CodeSystem type and instance endpoints**
  - **Next check** · Editions · run seven official suites, Nictiz #58 and ambiguous-expression controls.
  - **Close when** · Verify all four relation codes and indeterminate cases for the supported providers, then check advertised capability against live routes.
  - **2026-11-17 · Verified in focused testing.** Seven focused provider suites passed 105/105 across two runs.
  - **2026-11-17 · Verified.** Verified all 105 focused cases, including structural and indeterminate expression checks, and Nictiz #58 matched the captured 422 in R16. An instance operation on a cached CodeSystem also passed. R16 passed both official metadata tests, including the advertised operation. [Native controls](../../edition-providers.md#ecl)

- [x] **TX-019 · Unbounded procedural domains cannot always produce a finite expansion page**
  - **Next check** · Unassigned · test explicit finite includes and unrestricted includes for each open domain.
  - **Close when** · Verify requested direct offsets for enumerable sets and documented errors for unclosed grammars.
  - **2026-11-17 · Verified.** All 71 real HTTP controls passed across seven open domains, including finite imports, offsets, count-only and typed errors. Six CPT pages matched the actual native expander through offset 12,000. [Reproduction and coverage](../../../DEPLOYMENT.md#open-domain-paging)

- [x] **TX-011 · Validation can change the version on an echoed Coding**
  - **Next check** · Transport · compare input and response for explicitly versioned and unversioned Coding.
  - **Close when** · Verify original echo and resolved top-level version in single and batch. Report optional tolerance tags separately.
  - **2026-11-17 · Verified.** Pinned workers reproduced both complete Parameters on the respective releases in all seven outstanding cases. Dedicated single and batch controls verify explicit and missing Coding.version. Classification changed to edition drift. Strict verdicts were preserved. [Controls](../VALIDATION-PARITY.md#publisher-locale-and-coding-echoes-tx-008-and-tx-011)

- [x] **TX-008 · Localized displays and designation use can differ for ISO and inline concepts**
  - **Next check** · Integrating reviewer · compare Taiwan and Danish ISO pages using the same language and edition.
  - **Close when** · Preferred displays, designation use and inline fallback match same-source controls across direct pages.
  - **2026-11-17 · Verified.** Pinned comparison verified all 317 ordered code/display/designation rows for the French Taiwan and Danish requests, including 22 equal English/French labels. All 114 official language cases passed. [Locale and performance evidence](../VALIDATION-PARITY.md#publisher-locale-and-coding-echoes-tx-008-and-tx-011)

- [x] **TX-003 · Explain same-edition batch display diagnostics entry by entry**
  - **Impact.** Danish #89/#91/#93 and IKNL #31/#116 can return the same decision with different names in the issue. This affects what a validator offers as a replacement display.
  - **Next check · transport.** Compare each outstanding entry with single validation using the same language, cache and edition. Document eligibility for inactive descriptions and distinguish LOINC alternatives from SNOMED alternatives.
  - **Close when** every remaining diagnostic in the sample has a same-session single control and its own verified explanation or fix. Preserve severity, issue code, expression and display-policy differences in replay.
  - **2026-11-17 · Verified in part.** Thirteen SNOMED diagnostics across three batches differ on inactive labels. Four Danish #93 entries exercise LOINC alternative displays. [Entry-level evidence](../VALIDATION-PARITY.md)

  - **2026-11-17 · R3.** Single versus batch controls identify inactive alternative descriptions. Belgian #44 also has five different SNOMED diagnostic messages among 301 entries on the same edition. Keep eligibility and batch equivalence under review.
  - **2026-11-17 · Verified.** All 432 entries across five Publisher batches matched complete single HTTP responses in the same session. On the historical editions, all 18 differing warning entries have source evidence for the 25 inactive names offered by the historical validator. IKNL #116 was a single call and also has a batch control. [Per-entry evidence](../../../benchmarks/batch-session-controls.json)

- [x] **TX-018 · Multi-coding validation can succeed when one submitted candidate is invalid**
  - **Next check** · Unassigned · compare mixed valid/invalid CodeableConcept controls.
  - **Close when** · Verify the any-valid policy and individually retained diagnostic details on single and batch requests.
  - **2026-11-17 · Verified.** Real HTTP singles and a single ordered batch were run on the same frozen binary for known-invalid and unavailable companions in both coding orders. A known-invalid companion produces false. An unavailable companion with an accepted member produces true. Every complete nested response including all diagnostics was identical to its single counterpart. Q7 passed all 56 permutation cases. Evidence in ../.agent-scratch/fhirsmith-next/runs/mixed-validation.

- [x] **TX-017 · Unsupported SNOMED ECL may reject valid filters**
  - **Next check** · Unassigned · group failures from the official sct-ecl suite by operator using matching editions.
  - **Close when** · Verify each supported operator with positive/negative same-edition controls. Document remaining expressions and diagnostics.
  - **2026-11-17 · Verified.** Q7 passed all 233 official ECL cases. The native edition tests verify grouping, cardinalities, concrete values and membership against real stored relationships. Field projection from reference sets and description-valued expansions remain unsupported and return typed errors. See [supported operators and limitations](../../edition-providers.md#ecl).

- [x] **TX-022 · Expansion can omit warnings about the selected terminology release**
  - **Next check** · Unassigned · compare US #228 against the pinned worker at identical versions.
  - **Close when** the selected resource status yields the expected warning, with no duplicate warning for repeated clauses.
  - **2026-11-17 · Verified.** US #228 returns the complete pinned ExpandWorker response on the same ISO subdivision artifact after normalizing generated ID/time. Its source explicitly declares active. Both servers return 5,099 total, the same 1,000 rows and five expansion parameters. The historical mismatch stays strict. A repeated-clause regression verifies a single warning on an explicit draft release and zero on an active release (cargo test --locked expansion_warns_once_for_the_selected_draft_release). Evidence in ../.agent-scratch/fhirsmith-next/runs/iso3166-2-status.

- [x] **TX-001 · Reject unknown Dutch SNOMED concept-in operands during filter preparation**
  - **Impact.** IKNL #6 and #7 expand a ValueSet using operand 41000147108. #96, #105 and #117 validate against it. With Dutch 20260930, interpreting this as a list of literal codes can turn an invalid filter into a negative membership answer.
  - **Next check · integrating reviewer.** Check all five on the combined binary and run the valid reference-set union and exclusion controls in [edition tests](../../../tests/editions.rs).
  - **Close when** expansion returns the pinned 400 issue and validation the pinned 422 FILTER_NOT_UNDERSTOOD issue, both at preparation, and the positive controls return the right members.
  - **2026-11-17 · Fixed in provider.** Editions owner replayed the five requests against pinned FHIRsmith. Historical error responses differ. The adjudicator compares the complete pinned issue arrays.

  - **2026-11-17 · Fixed, R3.** Both expansions returned 400 and all three validations returned 422 with complete pinned issue arrays. Historical statuses were respectively 500 and 400. Reproduce the positive and negative controls with `cargo test --locked --test editions snomed_in_unions_refset_members_and_rejects_unknown_operands -- --ignored`.

- [x] **TX-010 · Belgian #116 depends on three resources from a truncated upload**
  - **Next check** · Integrating reviewer · replay with a known package digest and fresh session.
  - **Close when** · Upload and cache reuse each reproduce total 5,291 and the 1,000 ordered captured rows. Preserve the original unmodified replay result.
  - **2026-11-17 · Verified in focused testing.** With the three resources from the [published release package](https://build.fhir.org/ig/hl7-be/referral-uhmep/branches/release-3.0.0/package.tgz), both upload and cache reuse returned all expected rows. Reproduce with `python3 tools/check_belgian_cache.py /path/to/package.tgz`. The tool verifies the package digest.
  - **2026-11-17 · Replay artifact, R4.** Verified both phases against the same release executable used for R4. The historical request still fails on the unmodified replay because the prior upload was truncated.

- [x] **TX-002 · Return UCUM analysis and synonyms with correct designation use on expansion**
  - **Impact.** Danish #596 requests 1,000 members with designations from UCUM 2.2. A correct count can hide the wrong preferred text, synonym order or use coding.
  - **Next check · transport.** Compare raw contains rows from the combined server with the pinned ExpandWorker on the same essence and catalog. Compare the historical page separately.
  - **Close when** all same-source rows match in code, display and ordered typed designations, and lookup retains its independently tested designations. Track any different page membership separately.
  - **2026-11-17 · Fixed in projection, verification pending.** Expansion now distinguishes the primary analysis from synonyms.

  - **2026-11-17 · Verification failed, R3.** Total 1,357 and all 1,000 requested identities agree with the pinned worker. Only 941 complete rows agree. For /100{neutrophils}, the candidate adds an initial 1 to the primary analysis text.
  - **2026-11-17 · Fixed, R5.** All 1,000 ordered rows and the complete resource matched pinned FHIRsmith after normalizing the generated identifier and timestamp. A full-count control matched all 1,357 rows. Official UCUM passed 20/20 applicable cases. Reproduce the designation and independent lookup regressions with `cargo test --locked --lib ucum_`. Historical #596 remains a strict mismatch.

- [x] **TX-006 · Direct-offset and nested expansions can disagree on membership or parentage**
  - **Next check** · Composition · compare complete sets and parent paths, then request overlapping raw pages deep-first for Nictiz #103/#104/#107 and Danish #580.
  - **Close when** · Verify totals, uniqueness and stable overlaps at pinned editions. Record native-order decision separately from each missing or misplaced member.
  - **2026-11-17 · Deliberate product decision, R5.** Keep native traversal for these four partial pages. Matched pinned full sets of 124,411, 5,004, 37,543 and 277 distinct codes. Fifty-row deep windows agreed with raw wider slices and repeats after unrelated requests. Use `cargo test --locked --test editions publisher_hierarchy_windows_and_complete_membership -- --ignored` with the edition described in [edition tests](../../../tests/editions.rs). Historic partial-page differences remain visible.

- [x] **TX-007 · Version parameters can select an incorrect release or return the wrong issue**
  - **Next check** · Transport · rerun the remaining expansion cases with default, check and force parameters.
  - **Close when** · Each selector produces the expected edition, display, decision or typed error in single and batch. Verify unavailable concrete and wildcard versions.
  - **2026-11-17 · Verified in focused testing.** 188/208 official version cases passed in the focused run, including all 169 validations. The subsequent targeted run passed all 208 version cases. Combined replay verification is in progress.
  - **2026-11-17 · Fixed.** Official combined run passed all 208 version cases (39 expansion, 169 validation), and every Publisher call retained its R3 classification. Run `python3 tools/ecosystem_official.py --validator "$validator" --suites version --out ../.agent-scratch/fhirsmith-next/runs/new-version-check` against the replay profile. [Validation evidence and exact scenarios](../VALIDATION-PARITY.md)

- [x] **TX-014 · Requested definition can be missing from typed expansion properties**
  - **Next check** · Integrating reviewer · run explicit property=definition with includeDefinition disabled.
  - **Close when** · Selected rows return their definition with the expected property URI and type.
  - **2026-11-17 · Fixed.** Explicit definition selection passed the official definitions fixtures and the includeDefinition=false regression, including the property URI and valueString.

- [x] **TX-021 · Expanded designations can omit the source language**
  - **Next check** · Integrating reviewer · compare declared language on generic CodeSystems with missing designation.language and an explicit alternate language.
  - **Close when** source language is inherited where appropriate and explicit designation languages survive projection.
  - **2026-11-17 · Fixed.** The generic French CodeSystem control inherited fr on the unlabelled designation and retained de on the explicitly German one.

- [x] **TX-024 · Expansions can lose typed concept order, labels and weights from source extensions**
  - **Next check** · Integrating reviewer · compare extensions-echo-all and extensions-echo-enumerated alongside parameters-expand-enum-definitions3.
  - **Close when** the R4 property extensions preserve types, declarations and ValueSet overrides, with rendering and designation extensions preserved where supported.
  - **2026-11-17 · Reproduced.** definitions3 expected five declarations and received one on R6.
  - **2026-11-17 · Fixed.** Official extensions-echo-all, extensions-echo-enumerated and parameters-expand-enum-definitions3 all passed after projecting source, supplement and ValueSet concept extensions. Reproduce with the parameters and extensions suite selection in [official QA](../ECOSYSTEM-QA.md).

- [x] **TX-023 · Effective display language can be lost or select the wrong primary designation**
  - **Next check** · Transport · reproduce the official language fixtures with the language supplied by header, operation parameter and ValueSet.
  - **Close when** the effective language, primary display and eligible alternatives agree under all three sources, including a locale with no exact translation.
  - **2026-11-17 · Reproduced.** The official language suite passed 9/27. Missing language echoes and selection of an alternate over a base-language display affect different fixtures.
  - **2026-11-17 · Fixed.** Both complete official language suites passed (27/27 and 25/25), including in the combined 513/517 run. Publisher per-call outcomes were unchanged. [Controls](../VALIDATION-PARITY.md)

- [x] **TX-004 · Large LOINC validation batches can take longer than the SQLite reference**
  - **Next check** · Composition · profile the same 301 entries and compare complete responses.
  - **Close when** · Verify same answers, report reproducible cold/warm latency and account for measured regression.
  - **2026-11-17 · Verified in focused testing.** Focused 301-entry LOINC batch median fell from 75.25 to 12.79 ms. The pinned PR measured 32.11 ms. Composition is recording restarts, controls and overload recovery.
  - **2026-11-17 · Fixed.** The R4 binary cut the median for all 301 ordered, fully compared LOINC results from 75.25 to 13.19 ms. The two reference medians were 28.06 and 30.31 ms. The separate Belgian SNOMED control still differs on five diagnostics and remains under TX-003. [Reproducers and raw samples](../BENCHMARKS.md)

- [x] **TX-025 · Six previously passing overload validations changed on the broad official run**
  - **Next check** · Transport · replay overload/validate-all-good, validate-all-good2, validate-all-good4, validate-all-bad2, validate-bad-enum-code1 and validate-bad-unknown against the original and current binaries.
  - **Close when** each regression is explained and corrected or adjudicated against its own published fixture, and the suite shows no lost passes in the combined run.
  - **2026-11-17 · Reproduced.** Q2 gained 331 official passes and lost these six. The Publisher replay showed no regressions.
  - **2026-11-17 · Fixed.** The combined 39-suite Q3 run recovered all six formerly passing overload validations plus a seventh overload case. Every previous Q2 pass remained a pass. Eight overload comparisons and one Java runner error remain outside these six regressions.

- [x] **TX-005 · Swiss finite ValueSets include RFC 3986 codes**
  - **Next check** · Integrating reviewer · compare all twelve captured expansions and run the provider controls.
  - **Close when** · All twelve return the expected members/total, arbitrary valid URI validation works, and unrestricted enumeration produces the intended error.
  - **2026-11-17 · Fixed.** All twelve Swiss URI responses were strict matches in R9. Finite includes retained the original codes and displays. An unrestricted expansion returned 422 at counts 0, 1 and 50. [URI controls and request IDs](../BENCHMARKS.md)

- [x] **TX-009 · Unknown cache IDs and replay-created sessions yield different answers**
  - **Next check** · Integrating reviewer · replay the 21 cases with an unknown ID and an explicitly opened session.
  - **Close when** · Document both scenarios, including rejection of unknown IDs and visibility of uploads only to the issuing session.
  - **2026-11-17 · Replay artifact.** All 21 original unknown-ID requests returned the recorded 404 issue severity, code, typed coding and message identifier. In newly issued sessions, 20 returned 200 and one returned the expected terminology 422. Repeat with [the session control](../../../tools/check_unknown_sessions.py) against the replay profile, passing its ledger. TX-010 independently covers resource upload/reuse.

- [x] **TX-016 · Supplements defining additional codes can affect expansion and validation**
  - **Next check** · Editions · run extension-codes fixtures with the layer enabled, disabled and isolated to another client.
  - **Close when** · Allowed systems expose extension codes and properties only in the effective layers. Verify generic, ISO, SNOMED and ICF separately.
  - **2026-11-17 · Verified in focused testing.** First focused generic extension-code run improved from 10/36 to 35/36. Follow-up passed all 68 cases across generic, ISO, SNOMED and ICF. Cross-client isolation controls remain under review.
  - **2026-11-17 · Fixed.** The four official extension-code suites passed 68/68. The [private layer regression](../../../tests/layers.rs) checks isolation under the same reserved code. At offset 300,000 for a 519,624-member SNOMED expansion the medians were 10.22 ms without and 9.88 ms with the private layer. [Providers and reproduction](../../edition-providers.md)

- [x] **TX-026 · Overlapping versions of a CodeSystem can duplicate or incorrectly exclude expansion members**
  - **Next check** · Transport · test explicit same-system versions with versionsMatch enabled and disabled, then validate against the same exclude.
  - **Close when** all seven overload expansion comparisons and the separate excluded-code validation pass, and direct offsets remain consistent across the version boundary.
  - **2026-11-17 · Reproduced.** Q3 overload has 20 passes, eight comparison failures and one Java runner error.
  - **2026-11-17 · Fixed.** Q4 passed all 28 dispatched overload comparisons. The remaining Java runner case passes its published 4xx fixture in isolation. Regression coverage exercises version deduplication, excludes and direct offsets. [Validation evidence](../VALIDATION-PARITY.md)
