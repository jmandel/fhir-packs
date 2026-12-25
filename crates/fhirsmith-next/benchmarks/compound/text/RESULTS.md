# Narrow a new query before scoring, reuse a hot ranking for subsequent pages

Exact counting was the clearest gain. On 23 unseen inputs the prototype reduced median count latency from 2.80 to 1.00 ms, and 16 of 23 matched input pairs improved. Once a full edition-wide ranking already existed, it served repeated pages fastest. Building it first more than tripled median latency across all 69 unseen operations. The selected engine already filters before scoring many candidates, particularly for multiword search. [Per-input distributions and work](aggregate.json)

Each cell below gives HTTP median / p95 in milliseconds. These are sequential requests, across 23 chosen fixtures and three fresh processes per arm. Each input contributes one first-use observation per requested window and three subsequently repeated observations per window.

| Request | n per arm | Selected engine | Always rank globally first | Count or rank the restricted window |
| --- | ---: | ---: | ---: | ---: |
| Unseen exact count | 23 | 2.80 / 148.46 | 10.40 / 156.79 | 1.00 / 156.02 |
| Unseen first ten | 23 | 4.24 / 160.10 | 11.42 / 153.16 | 4.65 / 157.62 |
| Unseen middle ten | 23 | 3.53 / 25.73 | 8.64 / 50.63 | 3.35 / 25.22 |
| Immediate second page | 69 | 2.20 / 8.87 | 1.17 / 2.64 | 2.16 / 10.86 |
| Repeated exact count | 69 | 1.67 / 7.61 | 0.37 / 0.61 | 0.56 / 2.97 |
| Repeated first page | 69 | 2.21 / 8.44 | 1.15 / 2.30 | 2.14 / 7.32 |
| Repeated second page | 69 | 2.17 / 7.81 | 0.94 / 1.73 | 2.03 / 7.98 |
| Repeated middle page | 69 | 2.23 / 7.92 | 1.08 / 2.60 | 2.05 / 7.18 |

Two French controls expose an independent first-use source-language discovery cost. With both controls included, all 69 unseen operations had p95 of 160.10 / 156.79 / 157.62 ms in arm order. For the other 63, p95 was 19.97 / 35.86 / 20.74 ms. The prototype did not consistently improve first-use p95. The difference between input families is material; the dataset does not establish their relative frequency in production.

* **Narrow hierarchy.** The query `com` within diabetes retained seven of 11,159 global text hits. None qualified for detailed scoring under the global cutoff. The source had 686 descriptions to score in the global arm and zero in the restricted arm. Unseen count was 2.09 / 15.86 / 0.54 ms.
* **Property filter.** Searching `cerebr` within concepts with Brain structure as their finding site retained 198 of 1,720 global hits. Detailed scoring fell from 563 descriptions to 49. Unseen count was 6.80 / 14.03 / 4.01 ms.
* **Broad hierarchy.** Searching `neoplasm` within Disease retained 4,500 of 6,194 hits. Detailed scoring still required 732 of 918 descriptions. Unseen count was 20.49 / 23.00 / 14.66 ms; immediate second-page median was 7.92 / 1.28 / 7.53 ms.
* **Multiple words.** Searching `malignant neoplasm` within Disease still required 7,240 description scores to establish that both terms occur together. Unseen count was 19.05 / 33.37 / 23.46 ms. Reuse paid off for the next page, with corresponding medians of 19.19 / 1.23 / 19.66 ms.

Use the exact membership count before refinement for restricted indexed one-word SNOMED queries. The page still uses the edition-wide 200th vocabulary-size threshold with all ties; computing that threshold inside a small hierarchy can reorder results. A planner that sees repeated pages should take advantage of a completed edition-wide ranking. The best trigger for proactively building that ranking remains open. This experiment used different terms for its different structures, so it directly demonstrates reuse across windows, while the cache's reuse across distinct structures with the same term follows from its key and was not separately timed here.

All 115 full-verification requests and all 414 timed requests per arm had matching status and normalized full ordered responses. Full memberships comprised 12,722 ordered concept occurrences. Direct scanning of 44,886 active SNOMED description rows across 14 smaller scopes confirmed 1,624 matching concept occurrences. Middle pages for ten of the one-word cases fell inside the unrefined numeric-code tie region. The median process peak RSS over the three timing trials was 315.3 MiB selected, 321.6 MiB global-first and 313.6 MiB for the prototype. The release library suite passed 78 tests, and the two additional source-dependent native-search tests passed. [Reproduction and coverage](README.md)

## Where the published workload enters this executor

| Published family | Unique wire inputs | Observed execution |
| --- | ---: | --- |
| EX03 whole-SNOMED text | 282 | All 141 single-token terms at both requested page sizes, 20 and 100, use the unrestricted ranked cache. The implicit SNOMED ValueSet resolves to wildcard ECL. The provider recognizes it before compiling a structural set. |
| EX07 multi-system text | 1,702 | All 765 distinct terms are single tokens. Each clause contains a whole system and no structural filter. Every provider uses the unrestricted text path. The 516 three-system requests and 1,186 two-system requests ask for 10, 200 or 400 results. |
| EX08 compound SNOMED text | 1,920 | Each of 640 combinations supplies one anonymous SNOMED include with an is-a hierarchy and a coded property equality, plus an operation-level text filter. Each is issued at counts 10, 25 and 50, always at offset zero. All pass through bounded ranking. The 1,800 one-token queries also execute the scoped word bitset; the other 120 have two tokens and require same-designation scoring. |

In EX08, `count` is the caller's page size. Every request needs a page; none requests count zero. The provider computes total membership separately from the page boundaries. The timed upstream assertion checks for HTTP 200, an expansion and a nonempty page. Its known-entry check inspects ten returned rows. The independent oracle in this experiment checks the full total and order. [EX03 source](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/k6/EX/EX03.js#L10-L16) · [EX07 source](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/k6/EX/EX07.js#L12-L22) · [EX08 source and checks](https://github.com/HealthSamurai/tx-benchmark/blob/78bdffa769e21ac5d654f5dad412d1becf9d7e57/k6/EX/EX08.js#L12-L54) · [Input and trace counts](round0-shapes.json)

The source branches in the staged implementation are `src/engine/compose.rs:195` (implicit wildcard), `src/edition.rs:1212` (unrestricted ranked cache), `src/edition.rs:1237` (restrictive window), and `src/edition/search.rs:352` (indexed one-token guard). The count shortcut is at `src/edition/search.rs:403`. The bounded slice is at `src/edition/search.rs:641`. Run `python3 round0_shapes.py /path/to/upstream/k6/pools` to regenerate the shape counts. The optional `--trace` argument joins the instrumented server's per-request execution markers.
