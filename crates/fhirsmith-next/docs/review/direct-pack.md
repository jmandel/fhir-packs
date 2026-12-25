# Direct packing of uploaded CodeSystems

Follow-up to [byte parsing](byte-strings.md). The comparison uses a25e41a as baseline. [Local results](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/final/) include the binary hashes and individual block samples.

In the 1,024-concept benchmark, direct packing reduced CPU by 43–57% and HTTP latency by 37–50% with reuse off. CPU was lower in all 64 pairs for each encoding. The complex controls ranged from 1.2% lower to 0.8% higher CPU. The synthetic 24.2 MB upload used about 158 MiB less peak server memory.

## Scope and representation

A deferred JSON `tx-resource` is validated with the operation and read on first use. For CodeSystems with a nonempty concept array, the [direct reader](../../src/json_parse/flat.rs) handles concepts with a nonempty string code and optional string display and definition, in any member order. It copies plain quoted values directly into the compact JSON buffer. Escaped strings go through the existing decoder and get the same spelling as serde_json. When the catalog needs a digest, it hashes that text with the array delimiters and the rest of the resource in document order.

The header goes through the regular index constructor. The code table uses the [same duplicate handling](../../src/indexed/mod.rs) as the tree walk. An earlier occurrence establishes the ordinal and the last supplies the winning body. Codes may borrow request bytes while building. The finished index owns the compact text and codes and retains no request buffer. The packed node format, fact reader and resource reconstruction remain the same. No new cache or startup work.

The general path still handles nested concepts, properties, designations, modifiers within concepts, unsupported fields and malformed entries. Header modifiers are checked before attaching the packed array, which by construction cannot contain modifiers. The first prototype tried the direct reader even for a property on the final concept and [spent 11.9% more CPU](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/mixed/results) redoing the work. The operation scan now flags richer concept fields before packing starts. Malformed values in otherwise eligible fields can still cause a retry. A fallback preserves existing malformed-input behavior, including the missing-code discrepancy in [upstream #519](https://github.com/HealthIntersections/FHIRsmith/issues/519).

The public Rust metadata struct `ResourceMeta` gains a `complex_concepts` hint. Out-of-tree callers constructing it with a full struct literal must include that field. A false hint still requires the direct reader to validate each concept shape. No FHIR wire or edition format change is needed.

## Measurements

The [allocation test](../../tests/alloc_scaling/scaling_task157.rs) compares tree parsing plus indexing with materializing an already deferred resource. At 1,024 concepts with reuse disabled the request thread made 8,303 allocations on the tree path and 1,102 on the direct path. This excludes the common operation scan. Tests also compare the estimated bytes retained by the two indexes before fact lookups.

The [HTTP runner](../../tools/measure/validation_probes.py) validates one code against an inline ValueSet. Use the [same setup as before](cold-json.md#method), servers pinned to CPU 4, client pinned to CPU 2. Alternate server order per block and repeat with ports exchanged. Every response must match the baseline bytes. The main run uses a distinct fixed-width resource id per measured request, prepared before timing, and `FHIRSMITH_ANSWER_REUSE=off`.

```sh
taskset -c 2 python3 tools/measure/validation_probes.py "$port_a" "$port_b" \
  --pids "$pid_a" "$pid_b" --upload-text --unique --blocks 32 --repeats 48
taskset -c 2 python3 tools/measure/validation_probes.py "$port_a" "$port_b" \
  --pids "$pid_a" "$pid_b" --upload-shapes --unique --blocks 18 --repeats 24
```

Times are medians of block means in microseconds per request. Changes are median paired percentages. CPU sums server thread scheduler time. These serial loopback measurements do not establish concurrent throughput or actual client upload times.

### Plain concepts

| Request | HTTP before | HTTP after | Change | Faster / 64 | CPU before | CPU after | Change | Lower / 64 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| upload-1 | 243.8 | 218.6 | -9.6% | 59 | 129.3 | 112.6 | -13.7% | 59 |
| upload-32 | 287.2 | 249.4 | -15.6% | 61 | 159.7 | 124.6 | -21.8% | 64 |
| upload-1024-ascii | 1000.8 | 493.0 | -49.6% | 64 | 826.7 | 357.8 | -56.9% | 64 |
| upload-1024-utf8 | 1103.4 | 619.3 | -43.9% | 64 | 920.3 | 447.0 | -51.5% | 64 |
| upload-1024-escaped | 1271.6 | 799.6 | -37.1% | 64 | 1085.2 | 616.5 | -43.3% | 64 |

### Complex concepts

The property controls put one property on the first, last or every concept. The nested case places the same 1,024 concepts under one parent. The designation case adds one French designation per concept.

| Request | HTTP before | HTTP after | Change | Faster / 36 | CPU before | CPU after | Change | Lower / 36 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| first-property | 1018.7 | 1004.8 | -3.1% | 24 | 833.9 | 827.2 | -1.2% | 25 |
| last-property | 1010.1 | 1016.4 | +0.6% | 13 | 825.0 | 830.3 | +0.8% | 10 |
| all-properties | 1931.2 | 1927.9 | +0.6% | 16 | 1720.5 | 1731.3 | +0.4% | 16 |
| nested | 1704.4 | 1707.2 | -0.2% | 19 | 1498.6 | 1501.4 | +0.6% | 13 |
| designation | 1859.4 | 1856.1 | -0.9% | 23 | 1652.8 | 1645.8 | -0.4% | 21 |

### Default settings

These [default controls](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/final/default/) use new ids and 12 blocks of 20 per server order. The [repeated controls](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/final/repeat/) omit `--unique` with the same block sizes.

| Request | HTTP before | HTTP after | Change | Faster / 24 | CPU before | CPU after | Change | Lower / 24 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| upload-1 | 238.9 | 243.6 | -8.5% | 17 | 141.5 | 142.7 | -12.5% | 18 |
| upload-32 | 268.3 | 224.8 | -15.1% | 23 | 160.8 | 131.1 | -20.2% | 24 |
| upload-1024-ascii | 1040.8 | 518.9 | -49.6% | 24 | 895.3 | 387.9 | -56.9% | 24 |
| upload-1024-utf8 | 1189.9 | 654.2 | -45.3% | 24 | 1002.5 | 481.8 | -52.2% | 24 |
| upload-1024-escaped | 1407.1 | 837.4 | -39.9% | 24 | 1195.8 | 649.8 | -45.7% | 24 |

With default settings and identical repeated uploads, the 1,024-concept cases used 33.5–45.4% less CPU. Small repeated requests were mixed. One concept used 1.8% more CPU and 32 used 3.8% less.

### Unused uploads

The [unused control](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/final/unused/unused.py) validates against one small CodeSystem and also supplies an unrelated 1,024-concept CodeSystem that should stay deferred. It runs 24 blocks of 32 per order, with reuse off.

| Request | HTTP before | HTTP after | Change | Faster / 48 | CPU before | CPU after | Change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| upload-1024-ascii-unused | 403.0 | 385.8 | -4.2% | 39 | 223.1 | 211.6 | -5.7% | 41 |
| upload-1024-utf8-unused | 440.5 | 440.2 | -0.4% | 24 | 268.5 | 261.0 | -3.0% | 30 |
| upload-1024-escaped-unused | 527.9 | 503.9 | -4.4% | 41 | 345.6 | 322.2 | -7.4% | 47 |


## Large upload spot check

The [local generator](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/final/large.py) replaces the concept array of the first upload probe with 300,000 entries. The exact body is 24,189,344 bytes. Each node has a distinct decimal code, a display like `Item 000001` and a definition like `Example of term 000001`. This is synthetic and does not identify the contents of the historical traffic-log upload.

The client builds one byte buffer in memory, then runs one server at a time, in baseline, candidate, candidate, baseline order. Each process receives one small warmup and one large request, with reuse disabled. The four large responses were identical and validated successfully. Server peak RSS is the Linux process high-water mark immediately after the response, including the entire server and its request buffers. CPU is sampled at response time and may exclude subsequent background freeing work.

| Build | HTTP ms | Server CPU ms | Peak before MiB | Peak after MiB |
| --- | ---: | ---: | ---: | ---: |
| Baseline | 311.9 | 308.4 | 36.4 | 294.9 |
| Candidate | 126.1 | 123.0 | 37.2 | 137.4 |
| Candidate | 116.4 | 114.8 | 36.2 | 137.0 |
| Baseline | 303.5 | 299.8 | 38.5 | 295.0 |

The peak fell by about 158 MiB. These two observations per build illustrate the memory effect of skipping the tree. The paired smaller-request benchmark has a larger sample for estimating speed.

## Verification

* The [live probes](../../tools/measure/validation_parity.py) matched JS aad63954 on all 64 cases per release, R4 and R5. Seven additional cases cover rich concept shapes and escaped and literal Unicode codes.
* The [generated comparison](../../../.agent-scratch/fhirsmith-next/runs/direct-pack/final/compare.py) varied key order, duplicate codes, Unicode strings, nested concepts, unknown modifiers, codeless entries and other fields. Across 200 requests, two JSON spellings, R4 and R5, and two reuse settings, all 1,600 HTTP statuses and parsed responses matched baseline Rust. This check measures stability, including known behavior on malformed input.
* All 3,534 R4 and 206 R5 replay responses matched after normalization. Rust passed 479 expansion/validation round trips and 10 batch consistency checks.
* The official suite at 7c7c7fd9 produced the same 2,247 ordered results per release. R4 passed 2,214 and skipped 25. R5 passed 2,231 and skipped eight. Both kept eight failures covering six offline Estonian ecosystem cases, CPT paging and SNOMED inventory.
* Rust library, server, core, ecosystem, regression and allocation tests passed 976 with 114 ignored. Tests used release dependencies and the server package at optimization level zero with debug assertions. Benchmarks used normal release builds. Formatting of changed Rust files and Clippy with warnings denied passed.
