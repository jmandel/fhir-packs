# Rust validation profile after catalog changes

The strongest opportunity in this sample is repeated large inline CodeSystems. On two instances of the **same 59a67cb release**, the existing exact-text shortcut saved about 73% of server CPU on a repeated 40 KiB CodeSystem. This is a controlled comparison of two cache states, not a change shipped to the server. [Raw measurements and reports](../../../.agent-scratch/fhirsmith-next/runs/profile-59a67cb/).

## Repeated uploads

The [runner](../../tools/measure/validation_probes.py) validates one fixed code, varying the CodeSystem in the tx-resource parameter. Both servers warm up on the same request. One also saw the resource through a temporary session that ended before measurement. All measured requests resend the full body without a cache header. Each response must have the expected result and match the other server byte for byte. The two large requests differ by one space after the concept array's colon. The parsed values are equal.

Each row represents 48 paired blocks of 40 requests each, with the primed server's position reversed halfway through using fresh processes. Times are medians of block means in microseconds per request. Percentages are medians of paired changes. Both servers ran on CPU 4 and the client on CPU 2 over serial loopback HTTP. The CPU figures come from Linux scheduler counters. These figures do not estimate concurrent throughput or latency over a slow connection.

| Text seeded | Text submitted | CPU unprimed | CPU primed | CPU change | HTTP unprimed | HTTP primed | HTTP change | Lower CPU / 48 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Original | Original | 647.6 | 175.3 | −73.4% | 834.2 | 356.7 | −57.9% | 48 |
| Original | Extra space | 654.6 | 691.9 | +5.8% | 843.7 | 875.4 | +3.6% | 4 |
| Extra space | Original | 647.9 | 697.0 | +7.6% | 835.2 | 890.4 | +6.6% | 0 |
| Extra space | Extra space | 649.9 | 176.5 | −72.8% | 844.8 | 364.8 | −57.2% | 48 |

The resource itself was 40,917 bytes before adding the space. Smaller controls with 1, 32 and 256 concepts were below the [32 KiB threshold](../../src/http/duplicates.rs). Their paired CPU changes ranged from −2.2% to +3.0%.

### Why the difference persists

* Without a session, [the parser](../../src/json_parse.rs#L1290) validates the inline resource and records its location. When the operation needs the resource, [LazyEntry::get](../../src/catalog/lazy.rs#L96) parses its JSON and computes a digest before asking for the index. The unprimed 1,024-concept profile logged 8,040 upload-index hits and two misses across 4,021 requests including warmup. A high hit rate can coexist with substantial repeated parsing.
* When a [session binds a resource](../../src/http/dispatch.rs#L551), [remember](../../src/http/uploads.rs#L786) can associate a hash of the exact text with the parsed resource's digest. On a later match, [prepare_fast](../../src/http/uploads.rs#L131) can retrieve that index before materializing JSON. The bounded 1,024-entry table holds digests and lengths. The catalog must still have the index.
* With recognition active, a large nonmatching resource pays for locating its end and hashing the text before taking the ordinary path. Changing the primed spelling reversed the gain. The measurements include the whole request and do not isolate the cost of hashing alone.

## Single-upload regression check

Both binaries matched the SHA-256 values from the [previous run](catalog-borrow.md). Repeating its flat-one comparison with 48 blocks of 100 requests in each server order gave 121.5 versus 121.6 µs CPU, a paired change of −0.1% with 48 of 96 blocks lower. HTTP changed +0.6%. Stored-one CPU changed −0.2%. The separate upload-32 case is byte-identical to flat-one and showed −3.3% CPU in the shorter size sweep. The prior +2.5% CPU increase did not reproduce reliably. The data do not explain the earlier variation.

## Where CPU samples landed

These are percentages of sampled user CPU grouped by leaf symbol in the normal optimized binary. Old denotes 4d1aeab and release denotes 59a67cb. Each sample is assigned once. Columns cover selected families only. Hash includes SipHash and BuildHasher hash_one symbols. Parser includes fhirsmith_next::json_parse. Inlining can charge work to its caller, so these figures cannot be compared directly with the earlier [inline hash attribution](hashing-e78f9f5.md).

| Build and case | Samples | Parser | Hash | jemalloc | IndexMap | Catalog | UTF-8 | SQLite |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| old flat-32 | 6157 | 7.6% | 21.5% | 9.1% | 5.9% | 14.1% | 1.2% | 0.0% |
| old flat-one | 3565 | 18.4% | 6.8% | 7.3% | 5.1% | 7.4% | 2.1% | 0.0% |
| release batch-inherited | 8029 | 4.1% | 12.4% | 10.4% | 8.4% | 7.3% | 1.4% | 5.4% |
| release concept-32-4-unique | 4036 | 13.4% | 13.1% | 10.3% | 6.4% | 8.1% | 1.6% | 0.0% |
| release flat-32 | 6919 | 7.3% | 19.0% | 8.5% | 5.7% | 15.8% | 1.4% | 0.0% |
| release flat-one | 3847 | 19.2% | 6.9% | 7.5% | 4.8% | 7.3% | 2.0% | 0.0% |
| release imports-32 | 6085 | 6.1% | 19.0% | 9.5% | 10.8% | 12.1% | 0.6% | 0.0% |
| release installed-32 | 5528 | 4.7% | 16.0% | 10.2% | 6.0% | 15.2% | 0.8% | 0.0% |
| release installed-one | 2953 | 6.0% | 5.8% | 7.5% | 4.0% | 7.9% | 1.0% | 0.0% |
| release stored-32 | 5653 | 14.8% | 15.6% | 13.2% | 6.7% | 8.1% | 3.9% | 0.0% |
| release upload-1024 | 5297 | 42.6% | 4.6% | 16.6% | 8.0% | 1.5% | 5.1% | 0.0% |
| release upload-256 | 3578 | 34.3% | 4.9% | 13.8% | 6.7% | 3.1% | 4.4% | 0.0% |

## Reproduction

Use the [same release and sct-test setup](coding-resolution-517.md#how-to-repeat). Run the following on two fresh local servers. Repeat with the other port primed, then repeat both runs with `--prime-spaced`. Restart both servers before each comparison because exact-text recognition survives the session. Omit priming to compare two builds. Use the installed manifest from the [borrowed lookup comparison](catalog-borrow.md) for installed probes only.

```sh
taskset -c 2 python3 tools/measure/validation_probes.py "$port_a" "$port_b" \
  --pids "$pid_a" "$pid_b" --uploads --prime-upload-port "$port_b" --blocks 24 --repeats 40
taskset -c 2 python3 tools/measure/hash_profile.py "$pid" "$port" "$out" \
  --symbols --requests 4000 upload-1024
```

Use a fresh unprimed server for profiling. Linux perf sampled cpu-clock:u at 1,987 Hz with zero reported lost samples. Counts were 18,000 requests for flat-one and installed-one, 9,000 for flat-32, installed-32 and concept-32-4-unique, 4,500 for imports-32, stored-32 and batch-inherited, 8,000 for upload-256 and 4,000 for upload-1024.

## Frequency in IG recordings

The [transcript counter](../../tools/measure/upload_frequency.py) takes a directory of IG build call logs. The 2026-11-01 local corpus had 739,323 calls across 2,117 builds. Of 10,240 requests at least 32 KiB long, 843 were truncated or lacked a parsed object. Among the remainder, 717 large requests lacked a cache ID header or parameter.

Count only top-level tx-resource objects whose compact JSON was at least 32 KiB. The recordings contained 2,784 such resources with a cache ID and 594 without. All 594 without a cache ID were CodeSystems. **473 of those 594 occurrences (79.6%) repeated content seen earlier without a cache ID in the same build.** Repeats appeared in 47 builds, with at most 16 per build. The 16-build replay subset alone had no qualifying sessionless examples.

This measures repeated resource occurrences, including any within the same request. The counter preserves field order but the parsed transcripts lose original whitespace and escaping. The result cannot establish an exact-text hit rate, whether an operation used the resource, or expected savings across production traffic. The small fraction of builds affected argues for a targeted experiment.

## Correctness

The expanded [JS comparison](../../tools/measure/validation_parity.py) matched aad63954 on 46 of 46 HTTP statuses and parsed responses in each of R4 and R5, including both JSON spellings. Timed comparisons required byte equality within each case. No server code changed.

## Next experiment

Try registering a large sessionless tx-resource in the existing bounded table only after successful validation of its text and materialization of the corresponding index. Keep session bindings and release-specific lookup separate. Require identical output on duplicate keys, escaped strings, deep nesting, disabled reuse, evictions and equivalent JSON with different spacing. Measure unique uploads and mixed traffic as well as repeats. The miss penalty makes the actual rate of byte-identical repeats important. Count exact matches and misses on representative requests without retaining resource bodies. For single-use uploads, investigate folding the text digest into the existing scan to reduce work on misses.
