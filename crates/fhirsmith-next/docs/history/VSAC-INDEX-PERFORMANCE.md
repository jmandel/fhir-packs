# Extensional VSAC expansion paging

The paired test uses two canonical extensional ValueSets from the published EX04 workload and the locally installed `us.nlm.vsac#0.24.0` package.

| ValueSet | Canonical OID | Version | Listed codes | Native edition | Filter |
| --- | --- | ---: | ---: | --- | --- |
| CommonLOINCLabCodes | 2.16.840.1.113762.1.4.1267.17 | 20241009 | 18,566 | LOINC 2.83 | hemoglobin |
| MedicationBrandName | 2.16.840.1.113883.3.88.12.80.16 | 20240608 | 33,341 | RxNorm 20260302 | aspirin |

The test uses a fresh server for each ValueSet and binary. The cold sample is the first request to the server process after metadata readiness. SQLite readers and the application membership index start cold. The OS page cache is shared across runs. Each deep request returns 20 concepts, at offset 14,000 for LOINC and 24,000 for RxNorm. The following cells return the first 100 concepts and the first 20 filtered concepts. Each cell uses the same HTTP keep-alive connection and makes one initial request followed by nine warm repetitions. The comparator removes the generated expansion identifier and timestamp and compares the full remaining FHIR JSON. Array order, totals, page contents, warnings and provenance remain part of the comparison.

Steady-state paging uses a lazy, catalogue-scoped cache of native existence results for installed canonical ValueSets containing one explicit concept include. The native edition path identifies the exact source and the installed resource allocation identifies the exact definition. Cache entries hold only member and missing ordinals. Filters still consult the current native text provider and the current request's supplement layers. Annotations are matched with the current request's resolved language, and normal page hydration determines the final designation, property and display projection.

The path covers one LOINC, SNOMED CT or RxNorm inclusion with 1,024 to 60,000 distinct pre-coordinated codes. Imports, excludes, compose filters, stored expansions, active-only selection, UI-selectability selection, private definitions and private executable CodeSystem replacements use the existing path. Eight retained entries per release catalogue consume at most 3.7 MiB in 64-bit ordinal storage, plus entry and path metadata. A cold miss computes eligibility and code existence before publishing the entry. In-flight shared references may temporarily retain an evicted entry.

## Reproduction

Use the project scratch directory and the shared measurement lock. The output holds manifests, response captures and full digest and latency records.

```sh
runs=$(realpath ../.agent-scratch/fhirsmith-next/runs)
study="$runs/vsac-index-study"
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_vsac_index.py \
  "$study/base" "$study/gated" "$study/repeat" \
  --package "$HOME/.fhir/packages/us.nlm.vsac#0.24.0/package"
```

## Paired results

Durable evidence is in `runs/vsac-index-study/paired-gated`. All 60 measured expansions matched after removing the two generated primitives. The missing RxNorm member retained its original warning and the total stayed at 33,340.

- Baseline SHA-256 `1138373cb5640fb8fcabdb2b32732ad2aa4f35bb42c43a5354b031f34a4365ce`
- Optimized SHA-256 `65aaa16aebd2c421109b1635f6025c33cec0d999f43df6d2a468c62b4100e39e`
- LOINC terminology SHA-256 `c8bf63e9ff7d86056494a319a77d78f005e89c136754a332b37848232e6f27b3`, VSAC resource SHA-256 `fe70f324ca3601e1209144a78e9f5937e66a487fd6245e155cd283a27d17eb8b`
- RxNorm terminology SHA-256 `0c6eaa2f4a8d22fe25d47f9580e7fc62fe7355cf904aa3b2a741421f047a4765`, VSAC resource SHA-256 `64a4bee7ad8c99c551e46d92c3f46e6a8ee337b5983f5c39b040878392d97f4c`

| Dataset | Page | Initial ms baseline → optimized | Warm p50 ms baseline → optimized | Warm p95 ms baseline → optimized | Total |
| --- | --- | ---: | ---: | ---: | ---: |
| LOINC | deep | 110.91 → 88.92 | 63.93 → 38.38 | 65.09 → 41.07 | 18,566 |
| LOINC | first | 78.44 → 54.47 | 78.53 → 52.99 | 79.52 → 54.70 | 18,566 |
| LOINC | filtered | 112.27 → 76.49 | 110.59 → 74.34 | 130.58 → 77.13 | 172 |
| RxNorm | deep | 198.20 → 135.80 | 111.16 → 50.14 | 113.84 → 53.41 | 33,340 |
| RxNorm | first | 111.70 → 55.17 | 114.95 → 53.76 | 121.97 → 54.60 | 33,340 |
| RxNorm | filtered | 179.84 → 108.01 | 177.60 → 106.34 | 181.90 → 109.88 | 207 |

The first deep page builds the membership snapshot. Subsequent unfiltered pages can skip directly to their ordinals while filtered pages still evaluate native search and annotation text. The sample sizes describe this single-host paired experiment. They do not establish sustained multi-client capacity.

The same runner warms the installed LOINC membership index and then checks a private definition with reordered codes, a private executable CodeSystem override, and a private supplement designation. The private definition keeps its own order across requests, the override reports HTTP 422 for unknown listed codes, and the supplement-only text matches one private result and zero public results. The public page preserves its original rows after the reordered session request. An explicit 2.82 → 2.83 → 2.82 control checks both the known display changes for code `10328-3` and edition-specific membership in an installed 1,025-code fixture. The fixture includes a code present only in 2.83, so totals are 1,024 → 1,025 → 1,024 and the absent-code warning appears only on 2.82.

## EX07 inline multi-system text diagnostic

EX07 sends an inline ValueSet with whole-system includes. It therefore uses native per-provider text search instead of the installed extensional membership index. The paired run used the published `amphetamine` preflight and four unchanged pool requests against SNOMED CT International 20260701, LOINC 2.82, and RxNorm 03022026. Baseline `86f91741` and integrated `65aaa16a` returned identical complete normalized responses across all 44 calls per arm after excluding the generated expansion identifier and timestamp.

| Published filter | Requested count | Exact total | Warm median ms baseline → integrated |
| --- | ---: | ---: | ---: |
| amphetamine | 200 | 472 | 49.17 → 40.81 |
| tobramycin | 10 | 233 | 13.13 → 5.83 |
| ribs | 10 | 1,034 | 72.24 → 66.03 |
| griseofulvin | 10 | 107 | 9.31 → 4.65 |
| pepper | 200 | 343 | 42.16 → 31.42 |

There were five warm repetitions per published request, using one persistent connection per binary. The first `amphetamine` request took 58.83 → 74.61 ms on fresh server processes. The OS page cache was shared. These are diagnostic timings from one client.

For the flat paging controls, `amphetamine` totaled 65 SNOMED CT, 174 LOINC and 233 RxNorm concepts. Four-row windows at offsets 63 and 237 crossed both provider boundaries and matched the same raw rows in the full page. The `ribs` control crossed from 840 SNOMED CT rows into 194 LOINC rows at offset 838. Standalone totals summed to the combined total. The combined `count=0` and past-end pages carried the same total and returned no members on both binaries.

Each provider still builds its ranked ID list to compute the exact total even if an earlier provider filled the response page. That includes reading candidate descriptions, scoring and sorting, plus provider-specific checks such as RxNorm suppression. Page hydration adds further work only for returned rows. An edition-local, byte-bounded rank cache for repeated whole-provider searches is a plausible next experiment. It would need exact edition, language, query and activity keys, with request-owned layers and projection evaluated separately. Profile hit rates, ranking cost and size first. Broad terms and cold unique searches would still require native text evaluation.

From the repository root, after preparing the published pool and manifest as described in the Health Samurai run:

```sh
runs=$(realpath ../.agent-scratch/fhirsmith-next/runs)
flock ../.agent-scratch/MEASURE.lock python3 tools/benchmark_ex07.py \
  "$runs/r5-wire-repair-01/server" "$runs/perf-integrated-01/server" \
  "$runs/healthsamurai/manifest.json" \
  "$runs/healthsamurai/upstream/k6/pools/multi/multi-system-text.json" \
  "$runs/ex07-diagnostic-repeat"
```

Normalized bodies, request payloads, per-cell timings and the full binary digests are archived in `runs/ex07-diagnostic-01`.
