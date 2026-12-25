# Explicit lists as the execution domain for compound SNOMED queries

**Decision.** Keep the finite authored list as the source of order, annotations and candidate codes whenever the other inputs are provably open native SNOMED hierarchy predicates. Resolve the candidate codes in bulk, test only those IDs, combine include/exclude decisions, and project the requested page after computing the exact total. The largest 65,536-code serial case still benefited for a hierarchy with only 21 descendants. The published candidate retains the existing walk cap, version checks, cancellation and fallback for other provider semantics.

## First-use HTTP under concurrency

Each cell gives p50 / p95 in milliseconds among 50 distinct inlined requests. Both arms used a fresh server process, 12 workers, a synchronized loopback wave and an already populated host file cache. Each wave had 25 count-only and 25 five-row requests. The second repetition reversed arm order and generated new lists.

| List size | Strict descendants | Round | Released | Candidate |
| ---: | ---: | ---: | ---: | ---: |
| 128 | 124,411 | 1 | 22.91 / 29.59 | 27.29 / 35.24 |
| 128 | 124,411 | 2 | 26.66 / 33.09 | 31.59 / 38.65 |
| 257 | 124,411 | 1 | 1222.93 / 1858.48 | 33.20 / 41.86 |
| 257 | 124,411 | 2 | 1171.07 / 1803.89 | 28.60 / 38.66 |
| 4,096 | 21 | 1 | 297.37 / 460.10 | 197.74 / 278.77 |
| 4,096 | 21 | 2 | 389.50 / 603.36 | 219.30 / 317.07 |

## Serial HTTP and response checks

Two fresh processes per release executed the serial suite on R4 and R5. Each matched every numeric SQL membership/count and every ordered page against a recursive walk of original active source hierarchy links. Every pair also preserved its complete normalized FHIR response, including warnings and displayed rows. Only generated expansion timestamps and identifiers were removed. Each fixture includes authorship overrides, duplicates and a missing code. These inputs are deliberate scenarios and their frequencies do not represent Publisher or TermBox traffic.

| Operation in primary suite | Inputs per arm | Released p50 / p95, ms | Candidate p50 / p95, ms |
| --- | ---: | ---: | ---: |
| count | 80 | 14.56 / 256.62 | 2.38 / 31.45 |
| page | 80 | 13.91 / 241.56 | 2.65 / 28.92 |
| deep | 24 | 56.16 / 241.75 | 12.69 / 23.26 |
| validate-code | 64 | 8.20 / 14.93 | 7.69 / 14.57 |

The validation executor is unchanged. Its input representation and scalar membership answer serve as a control. The change is to the expansion plan.

| 4,096-code count shape | Released median, ms | Candidate median, ms |
| --- | ---: | ---: |
| three-imports | 251.05 | 25.67 |
| hierarchy-union | 276.45 | 30.66 |
| inner-exclusion | 1306.49 | 42.11 |
| list-outer-excludes | 240.89 | 33.99 |
| overlap | 70.45 | 35.47 |
| same-clause-filters | 58.59 | 26.09 |

The long-list control submitted fresh inline count requests in hierarchy-first order. Each cell below contains one R4 request per arm.

| Listed codes | Strict descendants | Released, ms | Candidate, ms |
| ---: | ---: | ---: | ---: |
| 16,384 | 21 | 279.0 | 155.0 |
| 16,384 | 4,776 | 237.4 | 100.4 |
| 16,384 | 124,411 | 434.4 | 101.0 |
| 65,536 | 21 | 996.0 | 500.8 |
| 65,536 | 4,776 | 935.4 | 378.0 |
| 65,536 | 124,411 | 1100.3 | 393.6 |

## Representation crossover

The primitive sweep varied list size independently of predicate selectivity over 519,624 stored IDs. The 70 cells each contained seven randomized authored lists. Source graph SQL independently verified all stored closures. The complete counts and ordered members matched the SQL oracle for all implementations.

The comparisons separate constructing the candidate operand, translating the predicate, applying the operation, and restoring authored order. A fresh list starts as IDs in authored order. A precompiled list already has the alternative representation. The primitive times exclude SQL ID resolution, parsing the inline FHIR payload, and projection; HTTP measurements include all three. Reported p95s across seven primitive observations are descriptive maxima.

- **Count.** For newly authored lists, borrowed direct membership beat converting both sides for a sorted intersection or compressed AND in 70/70 cells. With both operands already materialized, median wins were 1 direct probes, 2 sorted merges and 67 Roaring intersections.
- **Ordered.** For newly authored lists, borrowed direct membership beat converting both sides for a sorted intersection or compressed AND in 70/70 cells. With both operands already materialized, median wins were 20 direct probes, 20 sorted merges and 30 Roaring intersections.

A fourth choice converts only the predicate and keeps the candidate list in authored order. A sorted vector is competitive for a 21-member predicate, while a decoded compressed predicate supports quick membership for larger sets. The aggregate file includes these timings, the first-use validation of each stored bitmap, and both candidate-side conversion costs. The HTTP candidate uses the existing checked borrowed posting; the isolated CPU savings from changing the point reader are modest beside complete HTTP costs.

For 4,096 candidate IDs and 124,411 descendants, the following medians are in microseconds. Fresh timings include operand preparation from the same replicate; converted-input timings assume both sets are ready.

| Operation | Borrowed probes | Fresh sorted merge | Fresh compressed AND | Precompiled sorted merge | Precompiled compressed AND |
| --- | ---: | ---: | ---: | ---: | ---: |
| count | 53.03 | 465.39 | 180.40 | 132.45 | 0.64 |
| ordered | 55.20 | 472.39 | 230.70 | 142.30 | 50.95 |

Compressed postings in this edition range from very short runs to scattered members. Reuse, authored order and the physical representation determine the crossover. A single numerical cut-off at 256 listed codes mispredicted both a broad hierarchy and a 21-descendant hierarchy on first use. Large-list operand conversion is warranted by known reuse or by an already compiled operand, not solely by input length.

The tested SNOMED International 20250201 edition is fixed across arms. The evidence covers native hierarchy imports constrained by a closed list. Pure open expressions, case-insensitive providers, alternate membership rules, multi-hop graph predicates and ranked text belong to their own controls. The harness belongs to a separate experiment-only crate. [Aggregate measurements](tx055-sets.json) · [Portable driver patch](tx055-sets-harness.patch)

## Attribution control for 128-code inputs

These three additional 50-client waves reused the 128-code broad-predicate scenario with fresh seeded inline inputs. The separately rebuilt reference reproduced the released reference byte for byte. Both copies ran as separate fresh processes in each wave. The optional candidate reused the already resolved provider ordering when checking admission.

| Seed | Released | Identical rebuild | Candidate | Optional candidate |
| ---: | ---: | ---: | ---: | ---: |
| 21 | 27.56 / 33.88 | 26.39 / 33.53 | 31.51 / 40.21 | 27.98 / 37.74 |
| 22 | 32.20 / 39.03 | 25.09 / 33.71 | 30.62 / 37.78 | 21.48 / 28.88 |
| 23 | 25.33 / 34.02 | 27.02 / 33.49 | 23.35 / 31.32 | 25.74 / 32.64 |

Cells give p50 / p95 milliseconds. All 600 responses agreed with the recursive SQL count or ordered-page oracle and the complete normalized cross-binary response.

The short-input candidate p95 exceeded the released executable in three of five seeded waves and improved in two. The identical controls differed by up to 5.32 ms in a shared-host wave. Removing the duplicate provider lookup improved two of three comparisons against the candidate and regressed one. These waves establish a short-input watch point, with no reproducible causal attribution to provider selection. Keep the broadly tested candidate as the integration target. The optional change also preserved all six 257-code broad, 4,096-code narrow and compound-exclusion count/page responses in a separate R4 check.
