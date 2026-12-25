# Answer agreement on the 20 published Round 0 cases

The two Rust releases returned the same HTTP status and complete normalized JSON for all 28,697 distinct requests. The table shows how often other servers agreed with Rust on the specified fields and HTTP status. Every published input was also sent to local TermBox once at low concurrency. The two FHIRsmith engines received 176 spot checks apiece. A difference can come from ordering, projection, an edition, or a real semantic disagreement.

| Case | Fields compared with Rust | Local TermBox agreed / all distinct inputs | FHIRsmith classic agreed / sampled | FHIRsmith SQLite-v2 agreed / sampled |
|---|---|---:|---:|---:|
| FS01 | catalog multiset + total | 864 / 1,309 | 4/6 | 4/6 |
| LK01 | lookup display | 2,000 / 2,000 | 6/6 | 6/6 |
| LK02 | lookup display | 2,000 / 2,000 | 6/6 | 6/6 |
| LK03 | lookup display | 275 / 279 | 6/6 | 6/6 |
| LK04 | lookup display | 1,364 / 2,000 | 6/6 | 6/6 |
| LK05 | not-found HTTP status and issue severity/code | 2,000 / 2,000 | 6/6 | 6/6 |
| VC01 | validation decision | 2,000 / 2,000 | 6/6 | 6/6 |
| VC02 | validation decision | 2,000 / 2,000 | 6/6 | 6/6 |
| VC03 | validation decision | 1,831 / 1,831 | 6/6 | 6/6 |
| EX01 | complete ordered contains + offset | 8 / 6,576 | 2/6 | 2/6 |
| EX02 | complete ordered contains + offset | 89 / 256 | 3/6 | 4/6 |
| EX03 | complete ordered contains + offset | 0 / 282 | 20/20 | 20/20 |
| EX04 | complete ordered contains + offset | 2 / 116 | 20/20 | 20/20 |
| EX05 | complete ordered contains + offset | 591 / 954 | 4/6 | 3/6 |
| EX06 | complete ordered contains + offset | 1 / 39 | 0/6 | 6/6 |
| EX07 | complete ordered contains + offset | 0 / 1,702 | 20/20 | 20/20 |
| EX08 | complete ordered contains + offset | 862 / 1,920 | 20/20 | 20/20 |
| SS01 | subsumption decision | 775 / 775 | 6/6 | 6/6 |
| CM01 | translation decision + target system/codes | 228 / 228 | 6/6 | 6/6 |
| CM02 | translation decision + target system/codes | 373 / 430 | 6/6 | 6/6 |

For expansions, the table compares the rows. Rust and the two FHIRsmith controls also agreed on the presence and value of totals on all 80 affected-family spot checks. Local TermBox omitted the total on every published EX03, EX04, EX07 and EX08 wire. Rust returned a total on 110 of 116 EX04 inputs and on every EX08 input.

All 636 differing RxNorm lookup displays are designations of the requested code in RxNorm 03022026. Rust used the edition’s concept display in all 636. TermBox chose a prescribable name in 461, a Tall Man synonym in 122, and a synonym in 53. This is a display-selection difference on the same drug.

For CM02, both archived FHIRsmith engines match Rust on the HTTP status, translation decision and target projection on all 430 wires. Six fresh requests per engine reproduced the archived response hashes. Local TermBox differed on 57 of the 430. These include 15 missing-scope diagnostics and 42 differences in the translation decision.

Local TermBox changed its EX03 response between repetitions on some tied windows, including page membership for the terms `di` and `disorder` at both page sizes. The table uses the one independent response per input, so run-to-run variants can change individual agreement counts. The detailed archive records each variant.

See the [timing and adjudication report](selection-promotion.md), the [full local input census](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/answers/census.md), and the [field-level review](../../.agent-scratch/fhirsmith-next/runs/agenda-selection-promotion/answers/REPORT.md).
