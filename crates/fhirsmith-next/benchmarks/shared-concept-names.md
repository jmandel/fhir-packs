# Shared concept names, November 19

**Landed on local main at `6f3fcef`.** The twenty targeted correctness cases, the shared matching implementation and the measured search latencies supported adoption. The decision accepts a longer process restart for configured supplements and higher per-edition memory use.

The implementation uses one vocabulary of words and stems per primary language and source. It covers explicitly listed native RxNorm codes, package CodeSystems, configured supplements and client-supplied supplements. Name matches produce concept IDs. The expansion engine combines IDs from the visible sources with the structural selection. Multiword membership requires one source name that matches the query. Whole-edition native discovery retains its provider ranking and eligibility rules.

The implementation removes the separate SQLite FTS5 writer and query for installed supplements and replaces the old RxNorm explicit-list membership algorithm. The affected `src` files grew by 68 lines before their trailing unit-test modules, using the same counting convention as the earlier trial. The simplification is in the number of production search implementations we maintain. SQLite retains supplement facts and properties. The existing compiled-upload cache can reuse a private resource's index by digest while the session controls which resource revision is visible. Native RxNorm builds the postings once per edition when the server loads its catalog. An RxNorm-only comparison of the language-qualified build on this host took about 1.5 s to reach readiness and used about 42 MiB idle RSS, compared with 0.3 s and 24 MiB for the prior implementation. The final membership binary used 41 MiB at readiness in its HTTP correctness run. [Source-level trial and receipts](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/)

## Correctness

- The final binary matched both FHIRsmith engines on 20 targeted HTTP requests. These cover preferred displays, active and historical codes, private French supplement names, code prefixes and ambiguous English stems. In particular, `th` finds active RxNorm `104884` and `pancrease` excludes `pancreas extract`. A separate vocabulary audit matched the expected single-token candidate set for all 114,481 words and prefixes tested. [RxNorm results](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/rx-membership-answers/scores.json) · [Stem and language checks](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/stem-identity/scores.json) · [Vocabulary audit](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/stem-identity/audit.log)
- The benchmark replay returned the same normalized responses as the prior Rust server on 768 published wires across 20 families and 256 nonrepeating wires across four search families. Publisher returned the same normalized responses on 3,948 calls. THO 7.0.1 controls exercised an English preferred display and a French designation on the actual installed package. [Replay comparisons](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/qualification-membership-live-main.json) · [Package controls](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/package-controls.log)
- The Uzbek LOINC test covers a configured global supplement, a one-request upload, and a mutable session that supplies the resource once. The same code and display pages remain visible in the owning scope. Requesting another client's private supplement returned HTTP 422. [Scoped searches, replacement checks and timings](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/SUPPLEMENT-MEMBERSHIP.md)

## TermBox workload

For a comparison on the same physical host, see the [local TermBox head-to-head](local-termbox-round0.md). It includes the published input pools, a resource audit for each service and a separate comparison of requests with verified answers.

HTTP p95 in milliseconds, lower is faster. Both local Rust builds served the same 32 or 64 distinct sampled requests per family, cycled by 50 clients over a five-second window. The first second was warm-up. Each measured response had the expected HTTP status, including expected errors. Full body comparisons ran separately. All server answer caches and expansion ordering were off. Both servers used the same 85 current NLM API definitions. The published TermBox targets use upstream pools, catalog, weighting, duration and hardware. In particular, catalog search and VSAC expansion see different catalog contents. These numbers compare targets on a short sampled workload. Each family was run once per binary in this screen. The longer separate 50-client trials on the final binary measured 542.6 ms for EX04, 118.4 ms for EX07 and 35.3 ms for EX08. [Per-family inputs and raw timings](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/) · [Published target table](selection-promotion.md#round-0-at-50-clients)

| Case | Query | Prior Rust | Shared names | Published TermBox target |
|---|---|---|---|---|
| FS01 | ValueSet and CodeSystem search | 3.2 | 3.1 | 26.2 |
| LK01 | SNOMED lookup | 11.7 | 11.5 | 13.7 |
| LK02 | LOINC lookup | 13.6 | 13.2 | 14.3 |
| LK03 | Package CodeSystem lookup | 3.3 | 3.1 | 15.8 |
| LK04 | RxNorm lookup | 5.5 | 6.6 | 12.1 |
| LK05 | Unknown SNOMED lookup | 3.4 | 4.5 | 13.5 |
| VC01 | SNOMED implicit ValueSet validation | 8.8 | 11.8 | 14.2 |
| VC02 | SNOMED code and display | 8.9 | 9.0 | 13.5 |
| VC03 | SNOMED hierarchy membership | 9.2 | 12.0 | 13.6 |
| EX01 | SNOMED implicit paged expansion | 40.4 | 31.3 | 274.7 |
| EX02 | SNOMED hierarchy filters | 13.8 | 13.4 | 81.7 |
| EX03 | SNOMED text search | 55.2 | 55.1 | 436.6 |
| EX04 | VSAC expansion | 644.0 | 562.3 | 422.7 |
| EX05 | Intensional SNOMED expansion | 12.1 | 12.1 | 62.4 |
| EX06 | Intensional RxNorm expansion | 30.6 | 29.8 | 92.1 |
| EX07 | Multi-system text expansion | 126.5 | 119.1 | 114 |
| EX08 | Combined SNOMED filters | 36.7 | 36.0 | 57.5 |
| SS01 | SNOMED subsumption | 4.0 | 4.0 | 10.9 |
| CM01 | SNOMED replacement translation | 7.8 | 3.8 | 9.8 |
| CM02 | Package ConceptMap translation | 7.6 | 3.1 | 9.7 |

The candidate measured below the published target in 18 of the 20 families. VSAC expansion (EX04) and multi-system text expansion (EX07) remained above target. The previous Rust build also measured below 18 of the 20 targets. Individual runs on this host varied, particularly multi-system text search. For EX04, three longer follow-up measurements on successive integrated builds ranged from 545 to 552 ms at the steady end of the trial series. An earlier combined build recorded 1,189 ms, and the prior Rust server measured 618–631 ms in the isolated or targeted trials. [Longer-window timing logs](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/)

## Configured and private supplements

These are serial HTTP latency medians in milliseconds. Process startup is measured separately. Both builds enabled only the cache of compiled client resources. Each cold lifecycle started in a new process, and the warm sessions used three filters and multiple pages. Three independent cold samples support a median comparison. [Runner and individual samples](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/SUPPLEMENT-MEMBERSHIP.md)

| Operation | Observations per build | Prior Rust median | Shared names median |
|---|---|---|---|
| Fresh configured startup | 3 | 582.1 | 331.1 |
| Reopen existing configured index | 3 | 93.6 | 221.8 |
| First search after configured startup | 3 | 7.6 | 6.4 |
| One-request upload and search | 3 | 326.7 | 390.0 |
| Mutable session upload and search | 3 | 524.3 | 508.4 |
| First search after separate registration | 3 | 282.6 | 282.5 |
| Later search in the same session | 18 | 3.2 | 3.1 |
| Configured warm search for `glyukoza` | 9 | 2.2 | 1.9 |
| Configured warm search for `qon` | 6 | 24.3 | 16.7 |
| Configured warm search for `glucose` | 3 | 0.7 | 0.4 |

In the three complete lifecycle trials, the sum of the 22 HTTP requests rose from 2.038 s to 2.159 s median. This mix includes upload, registration and private-scope checks. Six configured warm pages together fell from 57.4 to 40.0 ms, and six private warm pages together fell from 72.1 to 47.7 ms. The one-shot upload median was sufficiently different between these runs to warrant a paired test. With ten fresh processes per build, alternating which ran first in each pair, the previous server measured 298.5 ms and the final build 303.0 ms. Six pairs favored the prior server and four favored the new one. Every response had the same normalized expansion. [Complete lifecycle](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/SUPPLEMENT-MEMBERSHIP.md) · [Paired cold uploads](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/paired-cold.log)

A configured supplement index for the 24,650-concept Uzbek pack shrank from 17.29 MB to 5.69 MB. The new implementation rebuilds its in-memory name postings on server restart. The earlier integrated build used about 12 MiB more anonymous memory with this pack in the measured warm process. The session change already on main reuses the digest and owned decoded body on a compilation miss. An isolated three-trial comparison with compiled-upload reuse enabled took 234 ms on the previous code and 198 ms after the change for the first search after registration. [Memory and startup](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/SUPPLEMENT-RESULTS.md) · [Isolated session experiment](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/ownership-report.md)

## Publisher and interactive workloads

Publisher replay p95 is in milliseconds. These 3,948 requests include 271 expansions and zero operation-level text filters. They primarily exercise shared catalog and session code. The timing control uses the same previous release binary, captured separately.

| Publisher cohort | Calls | Changed answers | Prior Rust p95 | Shared names p95 |
|---|---|---|---|---|
| development-r4 | 3534 | 0 | 14.08 | 12.69 |
| development-r5 | 206 | 0 | 4.68 | 6.84 |
| evaluation-r4 | 71 | 0 | 13.85 | 18.87 |
| evaluation-r5 | 137 | 0 | 8.89 | 8.79 |

On the eight-session interactive replay, the 75 matched final EHR edits measured 504.1 ms on prior Rust and 161.1 ms on the candidate from edit to response. The 129 matched agent expansions measured 138.4 ms and 102.0 ms HTTP p95. An earlier replay of the control had a substantially different tail. The matched responses establish parity on this workload. The observed variation limits the speedup we can attribute to the implementation. [Events and matching criteria](../../.agent-scratch/fhirsmith-next/runs/shared-concept-names/qualification-membership-live-main.json)
