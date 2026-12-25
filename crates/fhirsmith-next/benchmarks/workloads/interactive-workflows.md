# Interactive terminology workflows

These scenarios exercise the terminology server as a dependency of three different applications. An EHR requests suggestions as a person types, then checks the chosen code against the binding. An agent refines a search, selects a candidate it actually received, inspects it and validates it. A backend checks known codes against a specific terminology definition. The scenarios are authored or derived from edition data. They contain no observed EHR or AI-agent traffic.

## Coverage

| Profile | Authored cases | What is observable |
|---|---:|---|
| EHR picker | 7 workflows, 2 exploratory cases | Progressive typing, a pause with debounce, an edit/backspace, whole-system and bound searches, a French display, synonym discovery and selection. Visible feedback and final target rank are separate from lookup and binding validation. |
| Scripted agent | 5 workflows, 1 exploratory case | Specimen and method disambiguation, abbreviation and synonym search, multi-system retrieval, refusal to choose from an empty result, and verification of a retrieved coding. The script uses a known intended concept as the click oracle. It measures the server's contribution to grounded selection. |
| Backend | 3 workflows | Positive and negative hierarchy membership, different inline definitions reusing a canonical and version, and membership in the pinned VSAC CommonLOINCLabCodes list. |
| Generated development and holdout | 18 per split (9 EHR and 9 agent) | Each split spans SNOMED CT International 20260701, LOINC 2.82 and RxNorm 03022026. Per split, 12 scopes are explicit lists and 6 cover an entire edition. Each target has 12–32 source-identified near neighbors. |

[Authored EHR cases](ehr-sessions.json) · [Authored agent cases](agent-sessions.json) · [Authored backend cases](backend-sessions.json)

The default generator chooses active concepts from a fixed seeded partition, builds word-based prompts from their displays, and selects nearby concepts sharing an anchor word. Target codes, reserved distractor codes and same-system final prompts are disjoint across the two generated splits. Whole-edition search uses the same real database across splits. The sample favors multiword English displays with identifiable neighbors. It does not estimate the frequency of clinical tasks, reproduce natural-language model paraphrases or measure model decision quality. More cohorts can be generated with another seed. [Generator](../../tools/measure/generate_workflow_cases.py)

## How scoring works

- A client sends ordinary FHIR HTTP operations. The runner asks for flat expansion pages at the specified count and offset. It checks response type, page size, unique identities, explicit binding membership and any expected candidate set. When an expansion has a total, it must account for the returned page.
- The EHR sends a query after each dispatched edit. A configurable debounce coalesces edits until a pause. Earlier HTTP calls can remain in flight. A response that arrives after a newer edit is stale and cannot supply the final click. The benchmark preserves their server load. It does not simulate transport cancellation.
- **Final target on page** assesses a retrieval goal. When a broad query has several reasonable answers, a miss at the requested depth is still a useful quality finding. It does not by itself establish an invalid FHIR answer. Display assertions accept the authored source alternatives for that scenario.
- The runner sends a dependent lookup or validation only after the target appears on the actual returned page and the page passes its checks. An HTTP error cannot satisfy an empty-result/abstention goal. Returned HTTP errors, failed steps and blocked dependent calls remain visible. For a positive lookup or validation of a source-confirmed primary code, the edition manifest lets the runner flag any returned code or normalized code that identifies another active concept. When the display names that substitute, it records that too. The independent baseline audits also checked every reached generated lookup display against the source, accepting active alternate designations.
- The three exploratory goals request infix recovery, typo recovery and explicit OR. They have their own denominators. FHIR allows server-specific text filtering. [Search-language coverage](../selection-search-scope.md)
- Session wall time includes the scripted inter-keystroke intervals. Final-edit-to-page measures from the last scheduled edit through receiving the response, including debounce and client queuing. Raw HTTP time covers sending the request through reading its body. A matched-success comparison includes only case/copy pairs that both servers completed; rank and failure counts use all attempts.

## Reproduce

New agent and backend runs use NLM's API for CommonLOINCLabCodes. On 2026-11-19 its unversioned instance returned business version `20260403` with 18,562 LOINC members. The agent case explicitly requests this version. The backend case exercises the unversioned canonical, including two decisions that distinguish this definition from the older snapshot. For a new campaign, fetch the current instance, record its version and package digest, and verify the fixture assumptions before timing. Install the same snapshot in every comparison arm. The standalone adapter writes `local.nlm.vsac` and emits a resource manifest entry. Replace the historical VSAC resource input in the new campaign manifest with the adapter entry. CodeSystems referenced by the ValueSet come from their own editions. [Adapter instructions](../../docs/history/IMPLEMENTATION-PLAN.md#run-the-adapter) · [API source receipt](../../../.agent-scratch/fhirsmith-next/runs/designation-fts-candidate/nlm-current-receipt.json)

The November 19 Rust check used only the freshly fetched CommonLOINCLabCodes definition for VSAC. Both updated workflows passed. A serial replay of all 54 scenarios passed 48/51 ordinary workflows and 0/3 exploratory probes. This run verifies the data switch. The three-engine latency baseline predates it. [Rust run and manifest](../../../.agent-scratch/fhirsmith-next/runs/designation-fts-candidate/current-rust-itnpe49b/)

```sh
python tools/import_vsac.py --canonical http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1267.17 --output "$RUN_DIR/vsac"
```

The authored fixtures can issue requests with Python and an HTTP endpoint containing the indicated editions and packages. To reproduce the source-checked baseline, supply the edition manifest to the generator and the replay. Run from the repository root with a new output directory. To include generated cohorts, use Python 3.11 or newer, the pinned local SQLite editions, and a manifest referencing those files. The generator checks the input fingerprints and writes the source-derived corpora and provenance outside Git.

```sh
python tools/measure/generate_workflow_cases.py --manifest "$EDITION_MANIFEST" --out "$RUN_DIR/derived"
python tools/measure/replay_workflows.py \
  --base "$FHIR_BASE" --out "$RUN_DIR/candidate" --clients 8 --copies 3 --seed 128 --save-bodies --identity-manifest "$EDITION_MANIFEST" \
  --cases benchmarks/workloads/{ehr,agent,backend}-sessions.json \
          "$RUN_DIR/derived/development.json" "$RUN_DIR/derived/held-out.json"
python tools/measure/compare_workflows.py --timings "$RUN_DIR/control" "$RUN_DIR/candidate"
python tools/measure/compare_workflows.py "$RUN_DIR/control" "$RUN_DIR/candidate"
python -m unittest discover -s tools/measure -p 'test_*workflows.py'
```

Omit the two generated paths for an authored-only run. To compare builds, execute the replay against each endpoint using identical cases, concurrency, copies and seed. Each run writes a report with per-scenario and per-cohort results, input fingerprints and operation latency, plus a compressed event ledger. Reports identify the editions used to verify identity. The comparison requires the same inputs, editions, identity verification settings and scheduling parameters. It reports both final-edit latency where both engines returned the intended target and session latency where both completed every required step correctly.

Use `--timings` for the performance comparison. It pairs identical issued requests, reports their HTTP statuses and counts requests issued by only one side. Its session timings require that both sides issued the same steps and had no blocked follow-ups. It works with the original captures or the rescored ones.

To re-evaluate saved bodies, substitute `--rescore "$RUN_DIR/candidate"` for `--base "$FHIR_BASE"` and use a fresh output directory. The original event timings are preserved. The same mode accepts a whole trial matrix.

## Use alongside existing suites

Keep Publisher, the 20 Round 0 families, EHR, agent and backend outcomes visible separately when evaluating a change. First check for a lost correct binding decision, out-of-binding suggestion, or lost task. Then examine rank, first-edit usefulness, and latency on the same successful journeys. Test the observed tradeoff on another split or on suitably de-identified real traffic before assigning production weights. The synthetic concurrency and typing intervals are workload parameters, not a claim about typical EHR load. Three backend scenarios exercise important correctness boundaries but are too few to characterize high-volume batch throughput. [Measured baseline](interactive-baseline.md) · [Round 0 and Publisher results](../selection-promotion.md)
