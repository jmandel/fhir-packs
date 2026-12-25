# Interactive terminology baseline, 2026-11-19

At eight concurrent sessions, Rust usually answered the last picker edit faster than local TermBox, but Rust's p95 was slower in two of three rounds. On the same issued requests, Rust had lower EHR lookup and validation p95 in all three. [Scenarios and reproduction](interactive-workflows.md) · [All 54 cases](interactive-cases.md)

The timings on this page used the historical Round 0 VSAC snapshot. Use fixtures from `78421fa` to reproduce or rescore those captures. New campaigns use the [current VSAC workflow inputs](interactive-workflows.md#reproduce). The historical timings do not measure that newer source.

## Performance on the same inputs

These timings use the 51 ordinary synthetic workflows. Each cell lists the p95 in milliseconds for rounds 1, 2 and 3 in order. Each pair matches the same fixture, copy, step, edit, filter and requested coding. Search includes empty pages. Lookup and validation include every request sent to both servers. All paired HTTP responses were 200. The evaluation of response content has no effect on inclusion. Downstream calls that only one client issued have no counterpart to time.

| Metric | Pairs per round | Current Rust p95, ms | Local TermBox p95, ms |
|---|---:|---:|---:|
| EHR final edit to response, all 25 searches | 75 | 191 / 863 / 341 | 310 / 90 / 256 |
| EHR search HTTP, all edits and other search steps | 432 | 223 / 871 / 426 | 310 / 152 / 350 |
| EHR code lookup HTTP | 63 | 4.0 / 3.1 / 1.7 | 51.0 / 74.2 / 65.1 |
| EHR binding validation HTTP | 66 | 3.5 / 2.9 / 2.2 | 14.2 / 70.6 / 28.5 |
| Agent search HTTP | 129 | 77 / 75 / 74 | 93 / 74 / 78 |
| Agent session with all planned calls issued on both | 60 | 233 / 121 / 153 | 277 / 214 / 256 |
| Backend validation HTTP | 30 | 26 / 36 / 33 | 14 / 46 / 16 |

The median EHR final edit returned in 1.5–1.7 ms on Rust and 7.2–11.7 ms on TermBox. The corresponding single-session p95 was 9.5 ms on Rust and 60.9 ms on TermBox (25 edits per arm). With eight concurrent sessions, five Rust final edits in round 2 took 851–978 ms. All five spent at most 0.1 ms queued at the client's network executor, and almost the entire delay was inside the HTTP round trip. Those edits span both full-edition and explicit-list searches. The capture cannot divide that time between server queueing and operator execution. The three backend scenarios provide little evidence for a throughput conclusion.

**What the first keystroke measured.** Twelve generated EHR scenarios searched an explicit list, one letter at a time, with a requested page size of ten. The first letter begins a word in every listed concept. Rust's first response contained zero suggestions in nine scenarios, one suggestion in two and two in one. TermBox sent ten in all twelve. The Rust word index looks for an exact token when the input is a single letter and allows a prefix match on longer words. On the second letter both engines sent ten in all twelve. For example, a 25-code LOINC binding contained entries with the word *urine*. In the serial run Rust returned zero for `u` at 0.8 ms, then ten for `ur` at 92.6 ms from the start. TermBox showed ten at 8.4 ms on `u`. The scripted interval was 90 ms and Rust found the intended final target in all twelve bounded workflows.

At eight concurrent sessions, the median time from the first edit to a nonempty page that arrived before the next edit was 91.6–91.8 ms on Rust and 6.7–8.1 ms on TermBox across the three rounds (36 sessions per engine per round, including the final page if earlier responses were superseded). A client that starts sending requests at two characters avoids the measured one-letter interaction. The fixture supplies the cadence and request threshold. Real client prevalence is unknown.

For the 25-code LOINC example, a direct edition check found the word *urine* on all 25 concepts and a standalone *u* on zero, across their displays and active English designations. None of the identifiers begins with `u`. Rust reported `total=0` for `u` and `total=25` for `ur`, returning the first ten on the latter request. The one-letter rule also applies inside multiword queries. An earlier compatibility probe found that matching `b` by prefix in `hepatitis b` added *Hepatitis beta*, while both FHIRsmith engines returned only *Hepatitis B*. This explains why the same rule has different effects in a picker and in a completed query. [Search index branch](../../src/edition/search.rs) · [Earlier FHIRsmith comparison](../../docs/history/TEXT-SEARCH-CORRECTNESS.md) [Source fixtures and raw timings](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/) · [Matching rule in Rust](../../src/edition/search.rs)

A direct R4 replay against local FHIRsmith built-in (`1084d1eb`) and SQLite-v2 (`2e898cf8`) produced the same empty page and total zero for `u` on the 25-code LOINC binding. Both returned ten rows and total 25 for `ur`. Across all 12 bounded scenarios, both engines matched Rust's ordered codes and totals on **24/24** first- and second-edit pages each. Local TermBox returned ten rows on every first edit. This replay compares search output only. [Captured requests and responses](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/js-prefix-wf2ra4bx/summary.json)

## What each server delivered

These scores describe the fixture’s expectations. They are independent of the performance table above. A workflow succeeds when every required page, selection, lookup and validation meets its fixture. A script can select the intended coding only if the server returned it. The abstention case succeeds on a verified empty page. Counts below are distinct workflows. Each outcome reproduced in all ten attempts on its engine. The pre-selection Rust control and current Rust had the same outcomes.

| Profile | Current Rust | Local TermBox | What was checked |
|---|---:|---:|---|
| EHR picker | 23/25 | 8/25 | Progressive edits, final-page retrieval, actual selection, and the case's lookup and binding decisions |
| Scripted agent | 22/23 | 8/23 | Broad-to-specific searches, grounding in a returned coding, lookup and validation, or correct abstention |
| Backend | 3/3 | 2/3 | Hierarchy boundaries, changing inline definitions, and a versioned VSAC list |
| Exploratory search features, separate | 0/3 | 0/3 | Interior substring, one misspelling and an explicit OR expression |

Of the 51 workflows, 15 were hand-authored (Rust 13, TermBox 7). The other 36 were constructed from pinned editions. On the 18 development goals Rust completed 17 and TermBox 5. On 18 held-out goals Rust completed 18 and TermBox 6. The two splits share no target or reserved distractor codes or same-system final prompts. One seed and one query generator limit how far these results generalize. [Generator and coverage](interactive-workflows.md#coverage)

## Where the answers differed

| Case | What happened | Determination |
|---|---|---|
| Listed SNOMED CT, `heart attack` and `dyspnoea` | Rust omitted myocardial infarction and dyspnea, respectively. The pinned edition has both search terms as active designations. TermBox retrieved both intended codes. | Two genuine Rust retrieval gaps. Listed SNOMED text verification uses the fully specified name and a preferred synonym per language, which can discard matches already present in the word postings. This limits what a user can select. [Rust implementation](../../src/edition/search.rs) |
| Whole-edition LOINC, `serum follitropi` | All three engines returned ten relevant tests. None showed the intended one-hour post-challenge assay. | A missed task on an under-specified query. The visible alternatives fit the prompt. Treat refinement as a separate capability from choosing a target by its hidden ID. |
| First edit in a bounded picker | Every listed concept in each of 12 generated bindings has a word beginning with the typed letter. Rust returned zero suggestions on nine first pages, one on two, and two on one. TermBox returned ten on all twelve. Every server filled all twelve second pages. | A Rust interaction gap that final target rank hides. Rust's word candidate lookup requires an exact token for a one-character word. These inputs support testing a bounded-list prefix implementation. They give no demand estimate for global one-character searches. [Candidate lookup](../../src/edition/search.rs) |
| Generated SNOMED CT, `deficiency glucose 6 phosphatas` | TermBox showed the target at rank two on the preceding edit, then returned zero. Rust returned the single matching member of the explicit list. | A TermBox refinement miss on the specified prefix task. The capture does not isolate the cause. |
| Whole-edition search and ranking | Local TermBox also missed the intended general appendicitis code, a *Chlamydia* rRNA test and one zinc oxide formulation on their requested pages. | Page-depth failures. The generated lab and drug prompts omit distinguishing details and admit legitimate alternatives. A page miss alone does not establish a membership error. |
| Negative membership | TermBox accepted a serum/plasma glucose code against a urine-only LOINC list. On two calls it accepted an excluded RxNorm ingredient when different inline definitions shared the same canonical and version. Rust returned the three expected negatives. | Wrong membership decisions against the explicit definitions in those requests. These occurred in two authored workflows. |
| Validation identity on active primary codes | Local TermBox echoed the requested code and returned `result=true`, but also supplied a different `normalized-code` and the other concept's display. Its diagnostic described the different numeric IDs as differing by case. All 21 affected generated scenarios used explicit lists. | A wrong coding for these source-confirmed concepts. In the 32 generated tasks that reached validation, all TermBox lookups returned a valid display for the target, including four legitimate alternate RxNorm names. Twenty-one subsequent validations named a different active member. Neither Rust build showed this behavior. |

All six affected authored validation identities were checked independently against the edition. Every displayed row in the authored serial expansions had a valid source label for its code (104 rows in each Rust arm, 122 in TermBox). The same issue repeated in ten attempts per scenario. One of the six also failed its negative membership check. The table lists what the local server sent, without inferring how it picked the other member.

| Requested active primary concept | Coding identified by the local TermBox validation |
|---|---|
| Dyspnea `267036007` | Chest pain `29857009` |
| Myocardial infarction `22298006` | Old myocardial infarction `1755008` |
| Body temperature `8310-5` | Arterial oxygen saturation `2708-6` |
| Creatinine mass concentration `2160-0` | Creatinine molar concentration `14682-9` |
| Migraine without aura `56097005` | Migraine with aura `4473006` |
| Ibuprofen `5640` | Aspirin `1191` |

[Saved request and response ledgers](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/final/) · [Authored case adjudications](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/authored-adjudication.md) · [Independent authored identity audit](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/authored-identity-audit.json) · [All 21 generated code substitutions and their source designations](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/generated-identity-audit.json) · [Generated retrieval cases](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/generated-retrieval.md)

## Latency when the answer is usable

Each entry is a p95 in milliseconds from one run at eight concurrent sessions. For the EHR row we compare the same edits where both engines returned an acceptable page containing the target, even when the subsequent validation failed. The clock starts at the final edit and includes debounce and client queuing. For agents we compare the same complete, correct sessions and include every request in the journey. Counts are matched observations **per round**. Only two distinct backend cases passed on both engines, too few for a backend tail estimate.

| Metric | Matched per round | Rust p95, rounds 1 / 2 / 3 | Local TermBox p95, rounds 1 / 2 / 3 |
|---|---:|---:|---:|
| EHR final edit to selectable page | 63 | 143 / 851 / 337 | 304 / 84 / 203 |
| Agent complete correct session | 24 | 282 / 179 / 176 | 277 / 233 / 256 |

Rust's median final-edit delay was 1.4–1.6 ms on those matched pages versus 6.4–7.6 ms for TermBox. Rust still lost EHR p95 in two of three rounds. In the second Rust round, some copies of the same generated EHR cases returned in roughly 1 ms while another copy took over 850 ms. The baseline shows burst sensitivity without identifying its cause.

The earlier Rust build provides a separate comparison on its own set of matched successes. Current Rust improved EHR final-page p95 in all three rounds (174 vs 192, 851 vs 993, 337 vs 635 ms). For correct agent sessions it reached 233 vs 289, 121 vs 152 and 153 vs 188 ms. The comparison can be reproduced from the [source-checked ledgers](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/final-identity/) and the [per-round matched statistics](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/final-identity/comparison.json).

## Conditions and architecture implications

- The three arms were Rust `d9f7a20`, promoted Rust `133fbd2` and local TermBox `0.10.1-SNAPSHOT+9fb97ee`. Rust used `/r4`, jemalloc, ordering on and its response caches off. Local TermBox used its `/fhir` endpoint advertising R5. The servers had the same seven Round 0 packages and targeted SNOMED CT International 20260701, LOINC 2.82 and RxNorm 03022026. The published TermBox benchmark has no numbers for these new workflows. [Published and local Round 0 results](../selection-promotion.md#round-0-at-50-clients)
- There were 54 scenarios in each arm. We ran each once serially and nine times across three independently started concurrent rounds, rotating run order. That produced 1,620 sessions and 8,780 HTTP responses, all HTTP 200. Fewer dependent calls were issued when selection failed. Server and client CPU sets were disjoint and server measurements used the shared benchmark lock. The trial ordering, manifests and retained bodies are in the [run directory](../../../.agent-scratch/fhirsmith-next/runs/interactive-workflows-v1/).
- The next search experiment compares the existing word postings and a designation-level positional FTS5 index under the **same** binding and ranking rules. Include short prefixes, active synonyms, dialects, whole-system searches and large or computed selections. Record first visible suggestions, target rank, complete correct workflows and p95. Measuring mixed and isolated traffic with per-request queue and execution times would distinguish an expensive operator from unrelated wait time in the picker tail.
- Publisher remains the trace for publishing, Round 0 the published operation comparison, and these three profiles independent application checks. Preserve previous cases and report gains and losses per profile. No measured production mix justifies combining them into a single weighted p95. The agent uses a source-known target as the click oracle. Backend load, actual EHR typing patterns and autonomous model choice remain unmeasured. [Publisher baseline](../selection-promotion.md#ig-publisher-traffic) · [Implementation agenda](../../AGENDA.md)
