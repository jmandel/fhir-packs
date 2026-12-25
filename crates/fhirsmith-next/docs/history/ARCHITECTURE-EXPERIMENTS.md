# Experiment proposal for the FHIR terminology server

## Implementation after selection

Use the 20-case combined prototype as the integration base. TX-048 encodes the source-adjudicated outcomes in the ordinary benchmark workflow. TX-049 shares the name and code matcher across provider indexes, covering both installed and request-supplied resources, and corrects the SNOMED numeric-prefix path. TX-050 checks the integrated executable under the published workload and against Publisher traces. Preserve the original prototype, timings and raw checks as historical evidence. [Progress and acceptance criteria](workplan/WORKPLAN.md) · [Pre-fix cases](TEXT-SEARCH-CORRECTNESS.md)

The all-pool scorer exposed 47 positive VSAC request discrepancies beyond the original raw assertion. The implementation plan now also distinguishes whole-system description searches from explicitly listed SNOMED membership. The latter considers authored labels and the provider's significant designations, including those of a listed inactive concept when inactivity is allowed. Test the rule against source records and keep the full-edition relevance rules on the native path.


TX-050 added a first-use and repeat experiment after the correct listed-name rule raised EX04 p95 to 519.48 ms in a seven-second screen. With ten active definitions, retaining eight sets produced 438.76 ms. Sharing eligible filtered member ordinals under a bounded memory budget produced 31.46 ms. TX-051 adds a separate ingestion process for newer NLM releases. The server consumes a versioned resource package through the normal catalog, and Round 0 keeps its original, independently scored corpus.

**Decision requested.** Choose the internal representation and storage strategy for serving terminology editions, the binding model for inline definitions and client sessions, and the admission policy under mixed load. A useful outcome could be keeping SQLite, changing only the execution representation, adopting a mapped format for some providers, or retaining the current engine. The decision depends on end-to-end p95, correct answers, coverage, and operating cost.

**Status.** W1–W8 and the follow-up experiments have reported. The [target architecture and per-case results](ARCHITECTURE-DECISION.md) record the decisions, source checks and measured limits. The assignments below address the six cases where the bulk SQLite prototype still exceeds the published 50-client TermBox p95 and the four additional cases with fast timings and failed checks. [Measured results for all 20 cases](ARCHITECTURE-EXPERIMENT-RESULTS.md#published-termbox-comparison)

## Follow-up assignments against the published TermBox targets

Use the published 20 GB Docker allocation as the reference for the main performance comparison. The earlier 8 GiB combined server-and-driver limit was a locally selected stress test. Record its outcomes separately. The published TermBox Compose configuration includes PostgreSQL with 16 GB of shared buffers. [Upstream hardware allocation](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/) · [Database configuration](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/servers/termbox/postgresql.conf) · [Measured architecture decision](ARCHITECTURE-DECISION.md)

Each row is an independent assignment. Start with a few fixed requests that distinguish the competing explanations. Use the same inputs to compare each prototype with bulk SQLite, then run the affected upstream 50-client generators. Report each p95 against the published target in milliseconds. Repeat borderline results in three fresh processes and show all three values. Report raw benchmark assertions separately from answer correctness. To close a gap, reproduce the timing improvement, compare full responses and account for each failing input against its source edition, authored map or intended search behavior. A verified empty expansion or unmatched translation can be the correct answer. [Existing per-input audit](TX-BENCHMARK.md#untimed-semantic-checks)

| Owner and target | Architectural experiment | Evidence to return |
| --- | --- | --- |
| Search provider · EX07 multi-system text, 114.0 ms | Give each edition a way to count matches and emit ordered concept IDs. Merge the streams using the existing ordering and tie rules, deduplicate across overlapping includes, and read displays and designations for the caller’s page. Compare with the existing ranked indexes and bulk field reads. | Break down count, rank, merge and field retrieval by system combination, term frequency and requested count (10, 200, 400). Verify exact totals, ordered pages and full answers for unseen inline definitions, overlaps, languages and offsets. |
| Concept provider · LK01 SNOMED, 13.7 ms · LK02 LOINC, 14.3 ms · LK03 package, 15.8 ms | Test a single indexed read of the fields belonging to a concept. Compare SQLite and a compact per-concept record, applying version, language and supplement rules at request time. | At one and 50 clients, separate worker wait from concept resolution, property and designation reads, and response encoding. Check full default and explicitly requested fields. Keep RxNorm and missing-code lookups as controls. Repeat the borderline package result before investing in it. |
| ValueSet binding · EX04 listed expansions, 422.7 ms | Compare the current evaluator with reusable, edition-bound member IDs for explicit lists. Prepare installed definitions once and bind unseen inline lists on demand. Keep declared order and display overrides with the definition. | Measure first-use and repeated bindings separately, including imports, exclusions and edition changes. Diagnose the 44 bulk and 31 mapped failed assertions against their sampled requests. Check a first-seen Publisher inline expansion as well. |
| Resource catalog · FS01 FHIR search, 26.2 ms | Resolve the resource type, canonical URL and version using a compact catalog index. Count and page resource IDs before loading the FHIR resources needed to construct the response Bundle. | Compare full Bundles across broad and selective queries, small and large counts, and versions. Return p95 and peak memory in a fresh process and after the other 19 cases at the original 8 GiB limit. |
| Verify answers · EX02, EX05, CM01, CM02 | These four cases already clear the latency target. Retain the audited empty SNOMED intersections and unmatched translations as regression fixtures. Check any additional failing input against the installed source data. | Report assertion counts, disagreements with the source data and p95 separately. Preserve verified negatives and correct any demonstrated engine error. |

For changes shared across providers, retain the multi-hop graph and ordered Publisher replays as generality checks. Use the full 20-case run once the targeted measurements justify adopting a shared change. Publisher has a local baseline and no published TermBox target for these traces.

## Dispatch

Send one line to an agent, substituting a work package from the table.

> In `/home/jmandel/hobby/fhirsmith-next`, read `docs/history/ARCHITECTURE-EXPERIMENTS.md`. Own **W3**. Follow its assignment and the shared comparison protocol. Return the artifacts and handoff specified for that package.

| Package and owner | Can start | Handoff |
| --- | --- | --- |
| [W1 · Fixtures and reference answers](#w1-fixtures-and-reference-answers) | Immediately | Frozen development workload, evaluation workload and baseline variability to all owners |
| [W2 · Cost attribution](#w2-cost-attribution) | Immediately, using the existing release | Tail-cost breakdown and priority operations to W3–W7 |
| [W3 · Typed execution](#w3-typed-execution) | Immediately on the common source snapshot | Provider contract, test adapter and arm B to W4, W5 and W8 |
| [W4 · Bulk SQLite](#w4-bulk-sqlite) | Inspect data and plan indexes immediately. Integrate against W3's contract | Arm C and its cost and coverage measurements to W8 |
| [W5 · Mapped editions](#w5-mapped-editions) | Design layout and importer immediately. Integrate against the same W3 contract | Arm D, reproducible edition build and its cost and coverage measurements to W8 |
| [W6 · Inline definitions and sessions](#w6-inline-definitions-and-sessions) | Immediately on the common source snapshot | Four-way comparison and preferred session implementation to W8 |
| [W7 · Admission and mixed load](#w7-admission-and-mixed-load) | Build the arrival driver and measure the baseline immediately | Baseline capacity curve, then finalist curves and policy comparison to W8 |
| [W8 · Integration and architecture decision](#w8-integration-and-architecture-decision) | Freeze source and host settings at kickoff. Evaluate candidates as they arrive | Final per-workload scorecard and recommendation |

With three agents, assign W1, W3 and W6 first and give W1's owner the W8 kickoff duties. Then run W2 and the two storage prototypes as capacity becomes available. W4 and W5 can develop in parallel once W3 publishes a small working contract. W8 and W7 can use the leading provisional candidate for the mixed-load runs before making the final selection.

## Shared comparison protocol

- **Start from the same inputs.** W8 publishes a source snapshot, a reproducible release build, the binary digest, edition and package hashes, available CPUs, memory limit and client placement. The archived baseline binary has SHA-256 `5c03072702d7d324f57fa218d28066b6152be832b4a48a58b6e254f249b9d1a7`. If the working source has moved, measure its unmodified build as arm A and retain the archived series for context. Keep independent source copies for concurrent prototypes. [Baseline manifests, binaries and scripts](../../../.agent-scratch/fhirsmith-next/runs/p95-workloads-0LxU21) · [Machine-readable baseline](../../benchmarks/tail-latency.json.gz)
- **Compare equivalent work.** Use the same requests, count, offset, version, language, supplements and requested fields in paired runs. Compare normalized status and full responses, including ordered members, exact totals where required, typed properties, warnings and diagnostics. Track known baseline discrepancies by request ID against the independent references. In the first R4 replay, 117 of 177 tail calls differed from the historical reference. A correct fix can change an answer. An unexplained difference needs adjudication before its timing counts toward adoption. [Replay comparison rules](REPLAY.md#comparison-rules)
- **Coordinate measurements.** Use the host's shared measurement lock for timed runs, separate server processes and private session databases. Set the disk-backed temporary directory per the repo guide. Alternate arm order across at least three paired runs and show per-run values. Repeat comparisons close to baseline variability. Capture headline HTTP latency without tracing and measure diagnostic instrumentation overhead separately. [Local run conventions](../../AGENTS.md) · [Prior benchmark setup](TX-BENCHMARK.md)
- **Return a usable handoff.** Give the next owner the code revision or patch and base snapshot, a rerun command, a named run directory, a short findings report, and the comparison data. For timed runs, each summary row identifies arm, workload, operation or input cohort, repetition, load, cache state, offered and completed calls, throughput, p50/p95/p99, failed assertions, wrong answers, rejections, timeouts and fallback count. Retain request-level timings or trace IDs for matched analysis. State the prototype's coverage and open questions. Keep raw bodies, logs and edition files in the sibling scratch directory. W8 links completed runs in the tracker.

## W1 Fixtures and reference answers

> Own the workload and its oracle. Make it possible for another agent to replay identical inputs and tell a faster correct answer from a faster incomplete answer.

**Work.** Start with the existing 20 Round 0 cases and the 15 R4 and one R5 Publisher chains. Create a smaller fixed development stream covering lookup, membership, subsumption, ranked and filtered expansion, translation and batch validation. Include a mixed-system inline definition. Freeze expected outputs and measure A against itself to establish noise. Keep the published generators intact for final comparison.

**Generality workload.** Reserve whole additional Publisher builds for evaluation, keeping related variants together. Freeze unseen text terms, imports and exclusions, duplicate codes with competing displays, private supplements, edition switches, deep and count-only pages, and a computable code from a system with incomplete enumeration. Include a small group of sparse and broad two- or three-hop property queries, a reverse traversal and a same-role-group condition. For supported ECL, exercise HTTP. For VCL forms awaiting a parser, use equivalent typed operations with an independent relational oracle and identify the tested boundary. Freeze the evaluation inputs before tuning and keep them out of development feedback. [Replay corpus](REPLAY.md) · [ECL provider semantics](../edition-providers.md#ecl)

**Done when** a second owner can replay the development set, match the expected answers or named baseline discrepancies, and reproduce the counts. Return separate manifests for the two sets, expected answers, the comparison command, baseline p95 variability and the identity of any unavailable historical bodies. W8 owns final use of the evaluation set.

## W2 Cost attribution

> Identify work shared by several slow operations and distinguish CPU work from time spent waiting for a worker.

**Work.** Sample one-client, 50-client and serial Publisher requests. For each sampled request, relate admission delay, session and edition binding, selection or traversal, ranking, field retrieval and encoding to the same request's wall time. Pair this with CPU and allocation profiles, SQL statement counts, records examined and bytes returned. Include fast cases as controls. Build on the current point-operation timing hooks. [Existing timing coverage](POINT-PERFORMANCE.md) · [Timing implementation](../../src/timing.rs)

**Done when** the report identifies recurring costs by operation family and input shape, shows stage durations for requests actually in the p95 tail, and quantifies tracing overhead. Give W3–W7 a ranked list of hypotheses, along with evidence that would overturn each one.

## W3 Typed execution

> Build arm B. Determine how much work disappears when the engine carries compact concept identities and typed facts through a request while keeping today's edition files and read strategies.

**Work.** Own the common experimental provider contract. Represent an identity as an edition and a local concept ID. Preserve declared order, fact provenance, typed property values, cross-edition identity rules and coverage of open systems. Support membership, exact counts where meaningful, ordered windows, property traversal and bulk retrieval of requested fields. Supply an adapter over existing storage and fixtures that exercise it through the existing FHIR handlers. Publish the smallest working interface and smoke test early so W4 and W5 can begin integrating. [Current composition representation](../../src/engine/compose.rs) · [Provider semantics](../../ARCHITECTURE.md#5-query-semantics-and-the-provider-interface)

**Done when** W4 and W5 can run the same contract tests against a new backend and W8 can compare A and B through HTTP. Report which development operations use B, how many calls fall back, and whether lower allocation and CPU costs translate into p95 gains across operation families. Return the adapter, tests, runnable binary and A/B results.

## W4 Bulk SQLite

> Build arm C on W3's contract. Establish how far the existing relational store can go when whole selections and batches cross the database boundary together.

**Work.** Use indexed joins, bulk probes, exact counts and ordered reads on the real editions. Include narrow and broad filters, text ranking, page retrieval, and a property traversal in the common development stream. Agree with W5 on source editions, indexed fields, ordering and available relationship directions. Record SQL plans and statement counts on representative shapes. [Current edition provider](../../src/edition.rs) · [Bulk and ranked-search measurements](BENCHMARKS.md)

**Done when** the shared adapter tests pass, W8 can invoke C using the same FHIR requests as B, and the handoff includes C/B latency, CPU, coverage, index build time, disk footprint and resident memory. Identify capabilities served by the existing fallback and measure their cost.

## W5 Mapped editions

> Build arm D on the same contract and source data as W4. Determine whether a custom immutable format earns its additional operating cost.

**Work.** Build a reproducible importer for the agreed edition facts. Store code dictionaries, typed properties, text and hierarchy indexes, ordered access and typed relationships with forward and reverse lookup. Preserve role groups where they change meaning. Resolve unseen inline definitions at request time. Exercise the same HTTP cases as C and measure warm reads, verified cold edition pages, and several editions competing for the shared memory budget. Attribute mapped resident pages and page faults as well as private memory.

**Done when** W8 can rebuild the edition files, run D against C on equal index coverage, and inspect correctness, family-level p95, throughput, build time, disk size and memory. For selective traversal, increase unrelated edition data with the reachable edges held fixed. Report visited edges and p95. Flag a repeatable traversal p95 more than 25% slower than the relational reference outside baseline variation. If a relational fallback handles a shape, report its latency and frequency. [Existing edition layouts](../edition-providers.md#storage-and-cold-access)

## W6 Inline definitions and sessions

> Determine whether cheaper first-use binding, durable session revisions or reuse of parsed definitions will move Publisher p95.

**Work.** On one execution backend, compare current session binding with a durable revision that readers pin. Cross that comparison with request-local parsing versus a bounded cache keyed by resolved dependencies. Run all four combinations. Compare a new inline definition, a repeat, a canonical lookup after upload, and replacement of a nested import or supplement. Grow unrelated session contents while holding the query fixed. Exercise stateless, sealed and mutable modes, concurrent readers across replacement, cross-client isolation, and restart after an acknowledged write. [Session implementation](../../src/session.rs) · [Existing inline and session controls](TAIL-LATENCY.md#why-first-use-inline-requests-are-different)

**Done when** the handoff gives paired first-use and repeat distributions, full R4 and R5 replay results, cache and memory cost, and the option justified by those results. The baseline R4 p95 was 13.21 ms for 175 first-seen inline validations and 0.98 ms for 34 previously sent definitions. W8 needs both the effect on new definitions and the effect on the entire trace.

## W7 Admission and mixed load

> Test whether cheaper execution resolves the concurrency tail and whether admission changes provide an additional benefit.

**Work.** Build a fixed-arrival driver around the existing mixed-workload cases. Combine short lookups and validations with broad searches, expansions and batches. Run below, near and above baseline sustainable throughput. Preserve call order within each client during concurrent Publisher replay. Measure from scheduled arrival and report late sends as well as rejections, timeouts, and successful throughput by class. First compare A and the provisional finalist with the same worker budget and policy. Then hold the engine fixed and compare current reservations with cost-aware admission that keeps both short and long requests progressing. [Existing mixed-load driver](../../tools/benchmark_mixed.py) · [Admission and recovery evidence](BENCHMARKS.md#sustained-mixed-concurrency)

**Done when** W8 has per-class latency and completion curves at identical offered loads, recovery after overload, and a recommendation about whether changing admission is worthwhile. Include absolute numbers of slow calls completed so that rejecting or starving them cannot masquerade as a p95 improvement.

## W8 Integration and architecture decision

> Own comparability and the final decision. Publish which changes to adopt, which providers or workloads benefit, the cost of deployment, and the evidence behind each choice.

**Kickoff.** Capture the common source and hardware settings, distribute the resource budget, and coordinate timed runs. W3 owns the provider interface. W4 and W5 own separate backend implementations. W6 owns the session experiment. W7 owns the driver and admission variant. Integrate independently measured variants only after their individual effects are known.

**Final evaluation.** Use published TermBox figures as the external targets and direct timed traffic to the local arms. Run finalists through all 20 original Round 0 generators at 1, 10 and 50 clients, the complete serial R4 and R5 Publisher replays, W1's frozen evaluation set, and W7's mixed load. Give the strongest SQLite candidate and the mapped candidate the same memory and CPU budgets. Report each class separately and track correctness transitions by request identity. [Prior full distributions](TAIL-LATENCY.md) · [Published TermBox targets](https://healthsamurai.github.io/tx-benchmark/results/round-0/details/)

| Decision | Evidence to use |
| --- | --- |
| Typed execution and storage | A versus B identifies the gain from changing representation. B versus C identifies what bulk SQL adds. D versus the stronger SQLite arm determines whether a mapped format earns adoption. A proposed first bar for a new default format is a repeatable 25% p95 reduction in at least two distinct operation families at the same resource budget. Include index build time, disk, cold access and fallback coverage. A tie favors the existing deployment format. |
| TermBox workload | Preserve the seven cases already below the published 50-client p95 and work toward crossing the remaining targets. Show all 20 per-case p95s alongside p99, throughput and failures. Local hardware and SNOMED editions differ from the published run. |
| Publisher workload | The proposed first R4 goal is below 2 ms overall, from 3.89–3.99 ms on 3,534 calls, with lower p95 in both single ValueSet validation and expansion. Show first-use, successful and negative outcomes, call-weighted and equal-build-weighted results. Report R5 separately. Its 206-call baseline came from one build and its 25 expansions had a 152–163 ms p95. |
| Generality and admission | Publish repeatable regressions outside baseline variation, held-out traversal cost and fallback share. Select a scheduling change on class-specific p95 and completed work at equal offered load. A provider-specific gain can justify a limited rollout even if it falls short of the bar for a default. |

**Done when** one decision report links all manifests, raw results and rerun commands, states the disposition of each candidate, explains important regressions and correctness changes, and identifies any remaining uncertainty that could reverse the choice.
