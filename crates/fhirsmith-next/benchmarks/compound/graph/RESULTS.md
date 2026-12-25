# TX-055 · Choosing how to walk typed terminology graphs

On SNOMED CT International 20260701, the best of three physical plans changes with the number of edges actually reachable in each direction. For single-property existential equality on a small focus, the selected Rust change probes outgoing concept edges and intersects them with the already evaluated target predicate. A near-tie stress test motivated a conservative gate. Both endpoint cardinalities are known before choosing the plan. More involved grouping, concrete values, and reverse ECL refinements use their existing evaluation paths.

The general experiment measures the physical alternatives with SQLite and Python. The HTTP experiment tests the actual Rust implementation through anonymous inline FHIR requests. It preserves the complete requested page, including order and display values.

## Physical graph plans

Each cell gives the first call in milliseconds, warm p50/p95 in milliseconds, then the number of eligible edge rows delivered by SQLite over both probes. Each method opens a fresh read-only connection per cohort. The first call includes statement/page-cache setup on that connection. The host page cache was warm. There are 24 warm calls per cell, interleaved in seeded order. SQLite’s internal B-tree steps and Python data structure costs are included in latency, while the work counter only counts returned edges. Absolute timings are specific to this harness.

For the first shape, a start concept has focus on an intermediate concept which interprets a member of the destination set. Forward starts at the sources and executes both hops. Reverse starts at the destination set, walks incoming edges twice and intersects with the sources. Meeting at the middle walks the first hop forward and the second hop backward from the restricted endpoints. An independent declarative join over active source relations verifies every full set. The pinned edition contains 1,230 such paths, 1,145 distinct sources, 390 intermediates and 213 end concepts. The cohorts increase actual reachable neighborhoods. The label “rare” is relative to the complete two-hop path population. Its incoming single-hop posting can still be large.

| Cohort | Starts / ends / matches | Forward | Reverse | Meet at middle |
|---|---|---|---|---|
| 1-rare | 1 / 1 / 1 | 0.616 · 0.012/0.013 · 2 | 1.293 · 0.368/0.382 · 483 | 0.849 · 0.213/0.221 · 476 |
| 1-broad | 1 / 129 / 1 | 0.497 · 0.016/0.020 · 2 | 15.178 · 9.822/9.906 · 11,846 | 7.059 · 5.294/5.354 · 11,017 |
| 16-rare | 16 / 1 / 1 | 0.619 · 0.042/0.049 · 39 | 0.523 · 0.031/0.036 · 30 | 0.545 · 0.036/0.037 · 49 |
| 16-broad | 16 / 128 / 10 | 0.579 · 0.057/0.059 · 39 | 10.236 · 9.448/9.535 · 11,363 | 6.299 · 5.057/5.113 · 10,562 |
| 256-rare | 256 / 1 / 1 | 1.220 · 0.394/0.407 · 427 | 0.495 · 0.022/0.024 · 14 | 0.872 · 0.257/0.284 · 293 |
| 256-broad | 256 / 128 / 183 | 1.193 · 0.432/0.481 · 427 | 10.673 · 9.512/10.312 · 11,363 | 6.939 · 5.346/5.410 · 10,821 |
| 1145-rare | 1145 / 1 / 1 | 2.809 · 1.923/1.944 · 1,662 | 0.552 · 0.034/0.037 · 26 | 1.868 · 1.075/1.089 · 1,266 |
| 1145-broad | 1145 / 128 / 818 | 2.625 · 2.044/2.130 · 1,662 | 11.264 · 9.629/9.752 · 11,363 | 8.315 · 6.342/6.439 · 11,782 |

For the second shape, findings and procedures share an anatomical site through distinct typed properties (Finding site and Procedure site - Direct). Both constrained endpoints have outgoing edges to anatomy. Traversing through a popular site can reach many unrelated findings or procedures. Meeting at the middle intersects the sites reached from the two known ends. The source oracle joins their original forward relationship rows on the same site ordinal. These cohorts deliberately choose high-degree or low-degree intermediate sites.

| Cohort | Starts / ends / matches | Forward | Reverse | Meet at middle |
|---|---|---|---|---|
| popular-1 | 1 / 1 / 1 | 0.977 · 0.298/0.312 · 614 | 1.112 · 0.466/0.483 · 912 | 0.553 · 0.011/0.014 · 2 |
| sparse-1 | 1 / 1 / 1 | 0.557 · 0.011/0.012 · 4 | 0.633 · 0.012/0.017 · 7 | 0.648 · 0.011/0.011 · 3 |
| popular-8 | 8 / 8 / 8 | 1.995 · 1.338/1.693 · 2,907 | 5.608 · 4.290/4.597 · 7,707 | 0.636 · 0.046/0.093 · 32 |
| sparse-8 | 6 / 8 / 6 | 0.604 · 0.030/0.033 · 24 | 0.902 · 0.369/0.377 · 584 | 0.506 · 0.025/0.037 · 18 |
| popular-64 | 62 / 64 / 62 | 1.974 · 1.333/1.493 · 2,776 | 7.165 · 5.822/6.174 · 10,678 | 1.123 · 0.174/0.221 · 181 |
| sparse-64 | 33 / 16 / 33 | 1.018 · 0.393/0.401 · 770 | 0.925 · 0.380/0.393 · 593 | 0.591 · 0.069/0.080 · 63 |

When neither end restricts a popular intermediate, forwarding one set of ordinals per hop can be reasonable. For selective endpoints, the shared-site example supports keeping both forward and inverse adjacency available and carrying candidates through the expression. The per-node degree distribution matters even at a tied endpoint count. A general cost-based graph planner or per-property cardinality index would require more independent workloads before adoption.

## Selected HTTP behavior

The guarded implementation changes the existing fast path for exactly one named, concept-valued, non-reversed existential equality. It requires at most 256 focus ordinals and at least twice as many target ordinals as focus ordinals. It uses only active concept links for that property and returns a set of existing source ordinals. A scalar concrete property, a group, an explicit non-existential cardinality, or a reverse refinement continues through its corresponding earlier path. The query retains the same edition, input expression, page and requested display. This tests one measured planner rule and does not install a general graph compiler.

These tables show wall-clock p50/p95 in milliseconds. First means the first use of each distinct anonymous input in a freshly launched server arm. Repeats use the identical inputs and can benefit from the existing bounded predicate cache. OS disk/page caches were warm in every arm. The serial A/B then B/A runs alternated 90 distinct real inline expressions or controls each. Bodies were decoded and checked after the timed response arrived. The complete normalized ordered FHIR responses matched across arms for all 1,080 calls, including the exact status and issue for unsupported syntax. Forward and reverse projections, same-group success versus cross-group rejection, ungrouped cross-group success, and concrete numeric positive/negative all matched SQL controls.

| Family | n first / repeats per arm | Baseline first | Guarded first | Baseline repeat | Guarded repeat |
|---|---|---|---|---|---|
| one-narrow-many | 40 / 80 | 1.98/2.30 | 1.22/1.81 | 1.01/1.23 | 1.01/1.60 |
| one-narrow-hierarchy | 40 / 80 | 73.55/78.25 | 16.23/17.69 | 0.36/0.46 | 0.36/0.44 |
| one-broad-one | 40 / 80 | 0.78/0.86 | 0.78/1.53 | 0.66/0.74 | 0.68/1.25 |
| two-hop-membership | 40 / 80 | 2.22/2.58 | 1.22/2.55 | 0.97/1.41 | 0.96/1.69 |
| graph-sparse | 2 / 4 | 0.44/0.50 | 0.42/0.50 | 0.29/0.35 | 0.34/0.39 |
| graph-three | 2 / 4 | 0.42/0.48 | 0.49/0.49 | 0.30/0.37 | 0.36/0.41 |
| graph-broader | 2 / 4 | 1.11/1.13 | 1.00/1.10 | 0.68/0.74 | 0.70/0.74 |
| graph-reverse | 2 / 4 | 0.57/0.61 | 0.49/0.52 | 0.37/0.40 | 0.28/0.31 |
| graph-group-56242006 | 2 / 4 | 0.43/0.47 | 0.37/0.46 | 0.29/0.34 | 0.29/0.30 |
| graph-group-41355003 | 2 / 4 | 0.31/0.43 | 0.27/0.32 | 0.31/0.33 | 0.23/0.24 |
| cross-group-ungrouped | 2 / 4 | 0.35/0.41 | 0.33/0.38 | 0.30/0.36 | 0.29/0.30 |
| literal-1 | 2 / 4 | 0.39/0.42 | 0.43/0.44 | 0.27/0.40 | 0.35/0.39 |
| literal-3 | 2 / 4 | 0.37/0.37 | 0.36/0.90 | 0.27/0.33 | 0.36/0.49 |
| raw-dotted-property | 2 / 4 | 0.22/0.29 | 0.32/0.92 | 0.22/0.29 | 0.30/0.30 |

The 50-client A/B then B/A bursts used 100 genuinely distinct inputs per family per server before repeating those inputs. Two fresh server instances per binary yielded 200 first and 200 repeat observations per cell, 4,800 full responses in total. Each client maintains a connection through its assigned requests and starts at a barrier. Both client and server use the same 8-CPU affinity. Only the server preloads jemalloc. Short synchronized bursts test contention and have greater scheduling variability than sustained single-family throughput tests.

| Family | n first / repeats per arm | Baseline first | Guarded first | Baseline repeat | Guarded repeat |
|---|---|---|---|---|---|
| one-narrow-many | 200 / 200 | 19.97/31.88 | 16.14/27.05 | 9.41/13.89 | 9.98/14.69 |
| one-broad-one | 200 / 200 | 8.71/14.24 | 9.60/13.67 | 7.84/13.69 | 8.04/14.23 |
| one-narrow-hierarchy | 200 / 200 | 704.57/795.09 | 185.49/203.03 | 5.51/12.16 | 5.48/11.95 |
| two-hop-membership | 200 / 200 | 19.83/23.84 | 11.60/15.01 | 8.63/13.38 | 8.88/15.22 |
| high-out-low-in | 200 / 200 | 10.61/13.88 | 10.89/13.51 | 8.53/15.82 | 8.95/13.19 |
| shared-site | 200 / 200 | 9.56/13.45 | 9.86/12.95 | 5.94/12.39 | 6.71/13.31 |

The unguarded selection rule used any focus smaller than the target. The hostile cohort selected 32 concepts with high outgoing degree for Has active ingredient, and 33–34 mostly singleton destination postings. The median query had 171.5 available outgoing edges versus 41 incoming edges. This is the source-backed case for retaining target postings on near ties. Prospective global guarantees cannot be inferred from an edition maximum. The observed maximum active outdegree on any single typed numeric non-is-a property in this edition was 23.

| Family | Unrestricted A/B first p95 ms | Guarded A/B first p95 ms |
|---|---|---|
| one-narrow-many | 31.38 / 24.96 | 31.88 / 27.05 |
| one-broad-one | 15.19 / 13.57 | 14.24 / 13.67 |
| one-narrow-hierarchy | 776.64 / 212.18 | 795.09 / 203.03 |
| two-hop-membership | 20.89 / 14.51 | 23.84 / 15.01 |
| high-out-low-in | 11.69 / 14.41 | 13.88 / 13.51 |
| shared-site | 12.26 / 14.20 | 13.45 / 12.95 |

## Semantic boundaries

The service accepts SNOMED ECL through the FHIR compose filter property `constraint`. A concept projection with two or three dotted ECL attributes succeeded. The raw FHIR compose filter property `363702006.363714003` returned 422 and a not-supported OperationOutcome. This evidence establishes the tested ECL behavior only. No general VCL grammar, remote graph, or cross-system dotted-property support was added.

The 10075000 role-group control accepted the combination of method 360270004 and device 56242006. Substituting device 41355003 succeeded without grouping and failed with grouping, matching group IDs stored on the source relationships. A numeric literal 2.0 on concept 371145003 satisfied greater than 1 and failed greater than 3. Eligibility for the faster path includes property value type. A separate deliberately ill-typed request compared that literal property to two *concept* codes which happen to have internal ordinals 1 and 2. The old posting path matched numeric 2.0 against ordinal 2. The initial prototype removed that accidental match; the selected guard preserves prior behavior. We retain this as a separate compatibility discrepancy rather than claiming a typed membership pass for it. See `compatibility/results.json`. After these measurements, the standalone production correction in commit `1f34d5c8b14f9439802412ca5350fb7212e82094` addressed that discrepancy. The independent classic FHIRsmith engine and tx-dev on the exact edition both returned empty expansions. See `TYPE-ADJUDICATION.md` in the handoff.

## Reproduction

The harness requires Python 3 with SQLite JSON support, the Rust repo at source commit `64d98f76a9e8fd5c59c9efbc3113695869bcb76f`, and the licensed SQLite-v2 International SNOMED 20260701 edition with its normal word-sidecar. Paths are arguments. `graph_http.py` and `graph_load.py` reuse the repository's local HTTP server helper and typed canonicalizer. Four optional environment variables mentioned below identify your checkout, manifest, database and host lock. Apply `guarded.patch` in a second source copy to produce C. The three-arm compatibility diagnostic also needs the initial prototype built from `candidate.patch`. For the published 50-client numbers two small wrapper executables set `LD_PRELOAD=/usr/lib/libjemalloc.so.2` and exec the respective server. Our machine used CPU IDs 0–3 and 6–9; substitute your controlled allocation. All comparative runs use a shared host lock.

```bash
flock "$LOCK" python graph_bench.py --database "$DB" --out evidence
flock "$LOCK" taskset -c 0-3,6-9 python shared_site.py --database "$DB" --out evidence
flock "$LOCK" taskset -c 0-3,6-9 python graph_http.py --repo "$REPO" --manifest "$MANIFEST" --baseline "$A" --candidate "$C" --out guarded
flock "$LOCK" taskset -c 0-3,6-9 python graph_load.py --repo "$REPO" --manifest "$MANIFEST" --baseline "$A_JEMALLOC" --candidate "$C_JEMALLOC" --out load50-guarded
flock "$LOCK" taskset -c 0-3,6-9 python compatibility.py --repo "$REPO" --manifest "$MANIFEST" --baseline "$A" --unguarded "$INITIAL" --candidate "$C" --out compatibility
```

The retained scratch evidence contains full raw timings, request fixtures, result digests and expected returned code sets. The portable handoff includes aggregate measurements, raw-capture hashes and scripts for rebuilding those data. For the serial HTTP comparison, normalized wire responses are included for every input. The 50-client run verifies the SQL oracle, total, and cross-arm normalized whole-response digest for every returned body. The system and edition version are explicit in all graph fixtures used to score performance. The extra compatibility probe uses the single installed edition default. Machine-readable provenance is in `provenance.json`. The parent experiment owns ordinary TermBox-family and Publisher repeatability and the combined selected executable.
