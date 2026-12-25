# Interactive workflow results by case

Each row represents a single task repeated ten times per engine. The scores reproduced on every repetition. The earlier Rust build had the same outcomes as current Rust. For completed tasks the numbers are median / p95 session wall time in milliseconds across the nine concurrent attempts, including simulated typing intervals. With nine samples the nearest-rank p95 is the slowest observation. For incomplete tasks the cell identifies the failed check. Use the [paired profile-level timings](interactive-baseline.md#latency-when-the-answer-is-usable) to compare tail latency across engines.

## EHR workflows

| Case | Current Rust | Local TermBox |
|---|---|---|
| ehr-creatinine-specimen | Pass · 275 / 278 | wrong normalized code |
| ehr-french-temperature | Pass · 274 / 284 | wrong normalized code |
| ehr-headache-aura | Pass · 363 / 406 | wrong normalized code |
| ehr-metformin-formulation-edit | Pass · 905 / 1115 | Pass · 925 / 1328 |
| ehr-triage-dyspnoea | target missed | wrong normalized code |
| ehr-unbound-appendicitis | Pass · 1635 / 1716 | target missed |
| ehr-vitals-systolic-shortname | Pass · 275 / 420 | Pass · 303 / 438 |
| synthetic-development-loinc-ehr-1 | target missed | target missed |
| synthetic-development-loinc-ehr-2 | Pass · 455 / 1307 | wrong normalized code |
| synthetic-development-loinc-ehr-3 | Pass · 455 / 682 | wrong normalized code |
| synthetic-development-rxnorm-ehr-1 | Pass · 462 / 797 | Pass · 464 / 954 |
| synthetic-development-rxnorm-ehr-2 | Pass · 453 / 514 | wrong normalized code |
| synthetic-development-rxnorm-ehr-3 | Pass · 453 / 550 | wrong normalized code |
| synthetic-development-snomed-ehr-1 | Pass · 454 / 1242 | Pass · 466 / 706 |
| synthetic-development-snomed-ehr-2 | Pass · 454 / 801 | wrong normalized code |
| synthetic-development-snomed-ehr-3 | Pass · 454 / 648 | target missed |
| synthetic-held-out-loinc-ehr-1 | Pass · 456 / 1433 | Pass · 493 / 638 |
| synthetic-held-out-loinc-ehr-2 | Pass · 454 / 664 | wrong normalized code |
| synthetic-held-out-loinc-ehr-3 | Pass · 454 / 491 | wrong normalized code |
| synthetic-held-out-rxnorm-ehr-1 | Pass · 454 / 532 | Pass · 464 / 611 |
| synthetic-held-out-rxnorm-ehr-2 | Pass · 453 / 456 | Pass · 464 / 503 |
| synthetic-held-out-rxnorm-ehr-3 | Pass · 453 / 794 | wrong normalized code |
| synthetic-held-out-snomed-ehr-1 | Pass · 454 / 1334 | Pass · 498 / 682 |
| synthetic-held-out-snomed-ehr-2 | Pass · 453 / 789 | wrong normalized code |
| synthetic-held-out-snomed-ehr-3 | Pass · 454 / 1318 | wrong normalized code |

## Agent workflows

| Case | Current Rust | Local TermBox |
|---|---|---|
| agent-abstain-electrolytes | Pass · 1 / 44 | Pass · 4 / 51 |
| agent-aspirin-two-systems | Pass · 8 / 22 | Pass · 28 / 256 |
| agent-glucose-specimen | Pass · 8 / 22 | wrong membership |
| agent-hba1c-hplc | Pass · 175 / 1194 | Pass · 226 / 435 |
| agent-heart-attack-synonym | target missed | wrong normalized code |
| synthetic-development-loinc-agent-1 | Pass · 7 / 18 | Pass · 28 / 207 |
| synthetic-development-loinc-agent-2 | Pass · 17 / 64 | target missed |
| synthetic-development-loinc-agent-3 | Pass · 8 / 21 | wrong normalized code |
| synthetic-development-rxnorm-agent-1 | Pass · 5 / 53 | wrong normalized code |
| synthetic-development-rxnorm-agent-2 | Pass · 31 / 90 | Pass · 26 / 277 |
| synthetic-development-rxnorm-agent-3 | Pass · 4 / 205 | wrong normalized code |
| synthetic-development-snomed-agent-1 | Pass · 5 / 27 | wrong normalized code |
| synthetic-development-snomed-agent-2 | Pass · 11 / 233 | Pass · 28 / 71 |
| synthetic-development-snomed-agent-3 | Pass · 5 / 279 | wrong normalized code |
| synthetic-held-out-loinc-agent-1 | Pass · 6 / 153 | wrong normalized code |
| synthetic-held-out-loinc-agent-2 | Pass · 121 / 295 | Pass · 55 / 138 |
| synthetic-held-out-loinc-agent-3 | Pass · 7 / 144 | wrong normalized code |
| synthetic-held-out-rxnorm-agent-1 | Pass · 6 / 63 | wrong normalized code |
| synthetic-held-out-rxnorm-agent-2 | Pass · 40 / 57 | target missed |
| synthetic-held-out-rxnorm-agent-3 | Pass · 5 / 18 | wrong normalized code |
| synthetic-held-out-snomed-agent-1 | Pass · 4 / 65 | wrong normalized code |
| synthetic-held-out-snomed-agent-2 | Pass · 8 / 24 | Pass · 19 / 221 |
| synthetic-held-out-snomed-agent-3 | Pass · 5 / 39 | wrong normalized code |

## Backend workflows

| Case | Current Rust | Local TermBox |
|---|---|---|
| backend-hierarchy-boundary | Pass · 3 / 19 | Pass · 11 / 69 |
| backend-inline-definition-swap | Pass · 10 / 23 | wrong membership, wrong normalized code |
| backend-known-code-binding | Pass · 58 / 76 | Pass · 20 / 339 |

## EHR exploratory probes

| Case | Current Rust | Local TermBox |
|---|---|---|
| ehr-explore-amoxicillin-typo | target missed | target missed |
| ehr-explore-interior-ingredient-fragment | candidate set, page emptiness | candidate set, page emptiness |

## Agent exploratory probes

| Case | Current Rust | Local TermBox |
|---|---|---|
| agent-exploratory-or | candidate set | candidate set |
