# Cold CodeSystem upload costs

Follow-up to the [release profile](profile-59a67cb.md). The [local results](../../../.agent-scratch/fhirsmith-next/runs/cold-json/) compare the server at 0ab1ba1 with this change. The baseline executable matches 59a67cb by SHA-256.

## What changed

An uploaded CodeSystem is parsed and walked, then its concepts are stored as compact JSON so a large tree can be released. On first use the modifier check used to reconstruct the entire tree, including every concept, even to validate one code.

[Indexed::pack](../../src/indexed/mod.rs#L894) now runs the existing modifier check on the original tree alongside the language scan. It uses the same per-resource finding and reports any problem only when that resource is used. Finding paths preserve the original order, including codeless entries skipped by concept indexing. The [modifier walker](../../src/modifiers.rs#L68) writes array indexes directly into the path instead of allocating a string at each position.

This adds no cache or startup work. Indexing a CodeSystem that is packed but never used now includes the modifier scan. Deferred resources that are never indexed stay deferred.

## Method

The benchmark validates one code against an inline whole-system ValueSet and an uploaded CodeSystem. Both release servers ran pinned to CPU 4 and the loopback client to CPU 2. Each block alternates request order. A second run reverses the ports and server positions. Reported times are medians of block means in microseconds per request. Percentages are medians of paired changes. CPU is measured across server threads with Linux scheduler counters. These are serial HTTP measurements with warm processes. They do not predict concurrent throughput or network transfer time.

The [runner](../../tools/measure/validation_probes.py) generates a new fixed-width CodeSystem id for each measured request before timing a block. Both servers receive identical input and all responses must match the initial response byte for byte. Each 1,024-concept body has about 40 KiB of resource JSON. The second variant adds a space inside the resource. The concept values remain fixed.

Start both servers with `FHIRSMITH_ANSWER_REUSE=off` for the first comparison. The shutdown counters showed zero hits and stores for every reuse layer, with 19,420 and 19,400 upload-index bypasses respectively in the first run. Use the [same manifest as the previous profiles](profile-59a67cb.md#reproduction) and run each comparison twice, exchanging server positions on the second run.

```sh
taskset -c 2 python3 tools/measure/validation_probes.py "$port_a" "$port_b" \
  --pids "$pid_a" "$pid_b" --uploads --unique --blocks 24 --repeats 40
```

For the default-setting controls, restart without the environment override. Run 12 blocks of 12 requests per order with `--unique`, then 16 blocks of 30 per order without it.

### Answer reuse off, unique resources

| Concepts | HTTP before | HTTP after | HTTP change | Faster / 48 | CPU before | CPU after | CPU change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 270.0 | 273.3 | -0.1% | 25 | 140.4 | 137.8 | -1.9% | 28 |
| 32 | 362.8 | 350.1 | -5.0% | 37 | 180.3 | 170.6 | -8.4% | 38 |
| 256 | 611.0 | 502.7 | -17.2% | 48 | 418.4 | 317.2 | -24.3% | 48 |
| 1024 | 1502.6 | 1079.7 | -28.2% | 48 | 1285.3 | 865.0 | -32.5% | 48 |
| 1024, extra space | 1538.7 | 1112.6 | -27.4% | 48 | 1320.8 | 903.8 | -31.6% | 48 |

### Default settings, unique resources

| Concepts | HTTP before | HTTP after | HTTP change | Faster / 24 | CPU before | CPU after | CPU change | Lower / 24 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 291.9 | 305.5 | +3.8% | 9 | 188.8 | 195.1 | +3.3% | 11 |
| 32 | 334.2 | 304.2 | -6.0% | 20 | 195.6 | 174.8 | -10.1% | 21 |
| 256 | 654.0 | 549.9 | -16.1% | 24 | 455.6 | 366.3 | -20.1% | 24 |
| 1024 | 1622.7 | 1205.2 | -25.4% | 24 | 1399.4 | 998.4 | -28.6% | 24 |
| 1024, extra space | 1617.7 | 1232.9 | -23.5% | 24 | 1404.7 | 1019.0 | -27.3% | 24 |

### Default settings, repeated bodies

| Concepts | HTTP before | HTTP after | HTTP change | Faster / 32 | CPU before | CPU after | CPU change | Lower / 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 192.6 | 192.6 | +0.5% | 14 | 102.2 | 101.8 | +1.2% | 15 |
| 32 | 220.1 | 214.9 | -1.8% | 20 | 123.6 | 120.7 | -3.0% | 21 |
| 256 | 412.3 | 409.4 | -0.1% | 16 | 240.5 | 239.6 | -0.8% | 17 |
| 1024 | 858.6 | 871.6 | +1.0% | 12 | 654.8 | 663.8 | +0.8% | 13 |
| 1024, extra space | 864.2 | 849.4 | -1.3% | 21 | 652.0 | 650.9 | +0.0% | 16 |

### Interpretation

With reuse off, the 1,024-concept case used 32.5% less CPU and had 28.2% lower HTTP latency. Both 1,024-concept variants and the 256-concept case improved in all 48 blocks. Unique uploads also improved with normal reuse settings. The one-concept default case was 3.3% higher on CPU in that shorter run. Repeating that case alone in 96 blocks of 50 unique requests gave 2.7% lower CPU, so there is no reliable direction for the smallest case. Repeated identical uploads under default settings changed little.

The [profile runner](../../tools/measure/hash_profile.py) used `--symbols --unique --requests 1600 upload-1024` with answer reuse off on both release builds. Of 3,997 baseline user CPU samples, 349 landed in symbols containing `serde_json::de::` or `serde_json::read::`. After the change only two of 2,738 did. The initial byte parser still does roughly the same work, with 720 and 759 samples respectively. Its larger percentage of a smaller total reflects the removal of the later parse.

## Correctness

* The [expanded comparison](../../tools/measure/validation_parity.py) matched JS aad63954 on all 55 probes per release for R4 and R5 with Rust reuse off. These include five unique uploads and four modifier cases. The modifier cases covered root and nested refusals, a modifier inside an extension, and an unused CodeSystem.
* One extra malformed case differed on both releases. In the one-concept upload, add a nested concept with no code and a property carrying an unknown modifier extension. JS returned 500 for the missing code. Both Rust builds returned the same 422 for the modifier. The optimization preserves the existing Rust response. The exact probe is in the local run's `modifier_cases.py`.
* Replay showed zero normalized differences in 3,534 R4 and 206 R5 calls. Rust passed 479 expansion/validation round trips and 10 batch/single consistency checks.
* At suite revision 7c7c7fd9 the 2,247 ordered official results per release were unchanged. R4 passed 2,214 and skipped 25. R5 passed 2,231 and skipped eight. Both retained eight failures, six offline Estonian ecosystem cases, CPT paging and SNOMED version inventory.
* Rust library, server binary, core, ecosystem, regression and allocation suites passed 970 with 114 ignored. For tests, the server package used optimization level zero and debug assertions with release dependencies. The restored normal release binary matched the measured candidate by SHA-256. Formatting and Clippy with warnings denied passed.
* The allocation test compares first-use version checking for 32 and 1,024 concepts. Both made the same number of allocations on the calling thread. A separate test checks document order and multi-digit array positions when two unknown modifiers occur.

## Remaining costs

On the 1,024-concept cold profile the byte parser accounts for about 28% of remaining user CPU samples. Next, measure string decoding and construction on ASCII, non-ASCII and escaped FHIR text separately. Any change should preserve duplicate key detection, Unicode validation, nesting limits and digest equivalence. No changes to these parsing rules were needed here.
