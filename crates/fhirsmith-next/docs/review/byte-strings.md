# JSON string parsing on inline CodeSystem uploads

Follow-up to [cold uploads](cold-json.md). The baseline is 7a61031, with the same server binary as 70f9fce. [Local run files](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/linted/) include binary hashes, individual samples and parity results.

For a one-code validation with a 1,024-concept upload, the server used 3.9–6.7% less CPU and HTTP latency fell 2.4–5.5%. For an unused upload of the same size the server used 4.5–7.0% less CPU. The small controls showed less consistent gains. These serial loopback results do not establish changes in concurrent throughput or a production traffic mix.

## What changed

The [byte reader](../../src/json_parse.rs) scans a plain string up to a quote, backslash or control byte. It validates the span once and keeps a borrowed `&str` and its original offset. Escapes decode into a reusable `String`. The parser can copy either form into a JSON value without validating those bytes again. The same decoder handles keys, resource metadata and values. No unsafe conversions, extra caches or startup work.

For deferred uploads, keys and skipped values need only validated byte offsets. The scanner stops at the first non-ASCII byte or JSON special character. A closing quote finishes an ASCII span immediately. Otherwise the shared decoder continues at the stopping position and validates the full span. An earlier prototype that passed all plain spans through UTF-8 validation [increased CPU for unused uploads](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/unused/results) by 2.5–4.5%.

## HTTP measurements

Each R5 request validates one code against a fresh CodeSystem id, with answer reuse off. The shutdown counters showed zero hits and stores in all eight server runs. The [runner](../../tools/measure/validation_probes.py) prepares the encoded bytes before timing and requires identical response bytes. The large ASCII, raw UTF-8 and escaped bodies are 41,267, 54,579 and 73,011 bytes. The last two encode identical displays, including accented Latin text, Chinese characters and a supplementary Unicode character. Compare builds within a row. The rows differ in request length.

Use the [cold upload setup](cold-json.md#method), pinning both servers to CPU 4 and the client to CPU 2. Run each comparison twice, exchanging ports and server positions. The main comparison uses 32 blocks of 48 per order.

```sh
taskset -c 2 python3 tools/measure/validation_probes.py "$port_a" "$port_b" \
  --pids "$pid_a" "$pid_b" --upload-text --unique --blocks 32 --repeats 48
```

Times are medians of block means in microseconds per request. Changes are medians of paired differences in percent. CPU sums Linux scheduler time for the server threads. The client alternates server order every block.

| Request | HTTP before | HTTP after | Change | Faster / 64 | CPU before | CPU after | Change | Lower / 64 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| upload-1 | 244.6 | 239.9 | -1.5% | 37 | 133.7 | 130.4 | -2.3% | 40 |
| upload-32 | 343.5 | 336.3 | -3.0% | 42 | 167.9 | 162.3 | -1.7% | 45 |
| upload-1024-ascii | 1077.2 | 1041.0 | -2.4% | 50 | 880.8 | 842.2 | -3.9% | 56 |
| upload-1024-utf8 | 1191.3 | 1136.2 | -5.0% | 54 | 991.9 | 930.2 | -6.6% | 58 |
| upload-1024-escaped | 1379.7 | 1306.2 | -5.5% | 61 | 1169.5 | 1092.2 | -6.7% | 62 |

The [earlier build](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/final/results) measured 5.6–8.1% lower CPU on large uploads and a 0.2% increase on 32 concepts. A [repeat of the small controls](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/final/small/results) measured 1.9% lower CPU on 32 concepts. The tables use the final release binary after a lint cleanup changed how escaped key bytes are sliced. The difference between runs is a reason to be cautious with small percentages.

### Deferred resource control

The [unused control](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/linted/unused/unused.py) validates against a one-concept CodeSystem and supplies a second, unrelated 1,024-concept CodeSystem with a changing id. Only the latter varies in display encoding. This measures the cost of scanning an upload the operation never needs to materialize. Each order runs 24 blocks of 32 requests.

| Request | HTTP before | HTTP after | Change | Faster / 48 | CPU before | CPU after | Change | Lower / 48 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| upload-1024-ascii-unused | 433.3 | 427.9 | -2.6% | 32 | 254.1 | 249.8 | -6.3% | 36 |
| upload-1024-utf8-unused | 513.9 | 482.3 | -5.4% | 32 | 323.0 | 306.3 | -7.0% | 35 |
| upload-1024-escaped-unused | 564.1 | 543.7 | -2.7% | 35 | 369.4 | 351.7 | -4.5% | 45 |

## Isolating the parser

The [local harness](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/linted/parser.rs) compiles the two parser source files into one optimized executable with jemalloc. The input is the same 1,024-concept request per encoding, without the changing id. It verifies equality of parsed values and digests. Each stage runs independently on CPU 4 with one warmup pair and 32 alternating pairs of 24 calls. Times include dropping the result. These are wall times from a separate build under shared machine load. They help identify where time is spent.

* Scan calls `parse_operation` on the whole request with deferral enabled and verifies one deferred upload.
* Build calls `parse_value_fast` on the resource slice.
* Digest calls `parse_value_with_digest` on that slice, building the value and streaming its canonical digest.

| Text | Stage | Before µs | After µs | Paired change | Faster / 32 |
| --- | --- | ---: | ---: | ---: | ---: |
| ascii | scan | 88.7 | 64.2 | -27.8% | 32 |
| ascii | build | 336.5 | 319.3 | -5.3% | 29 |
| ascii | digest | 390.0 | 372.3 | -4.6% | 30 |
| utf8 | scan | 128.8 | 112.2 | -13.0% | 32 |
| utf8 | build | 408.7 | 354.2 | -13.1% | 32 |
| utf8 | digest | 475.6 | 420.9 | -11.8% | 32 |
| escaped | scan | 196.4 | 173.3 | -12.0% | 31 |
| escaped | build | 479.5 | 432.2 | -9.7% | 32 |
| escaped | digest | 590.3 | 541.6 | -8.0% | 32 |

## Correctness

The existing tricky-string and number test now compares the fast parser directly with serde_json. Its former reference delegated to the same fast parser. Separate tests check escaped and literal forms against a shared value and digest, preserve the original deferred resource span and metadata, and reject malformed UTF-8 before, between and after escapes. Both eager and deferred readers see the invalid bytes.

A [differential check](../../../.agent-scratch/fhirsmith-next/runs/byte-strings/linted/mutate.rs) changed each byte of one 241-byte Parameters request containing mixed literal and escaped Unicode to every other byte value. All 61,455 variants matched the previous parser in value and digest parsing and in both operation modes, including the error or deferred metadata. This covers single-byte substitutions in this example.

* The [live validation probes](../../tools/measure/validation_parity.py) matched JS aad63954 for 57 requests each on R4 and R5, including both encodings of the Unicode upload. The separate missing-code behavior tracked in [#519](https://github.com/HealthIntersections/FHIRsmith/issues/519) is outside these probes and remains unchanged.
* Replay found no normalized response changes in 3,534 R4 and 206 R5 calls. Rust passed 479 round-trip and 10 batch consistency checks.
* At official suite revision 7c7c7fd9 all 2,247 ordered results per release matched the baseline. R4 passed 2,214 and skipped 25. R5 passed 2,231 and skipped eight. Each retained eight failures covering six offline Estonian ecosystem cases, CPT paging and SNOMED version inventory.
* Rust library, server, core, ecosystem, regression and allocation tests passed 972 with 114 ignored. The test profile used optimization level zero and debug assertions for the server package with release dependencies. The allocation suite ran before the final Clippy cleanup of the escaped-key byte slice. The other Rust suites, differential check, HTTP comparisons, replay, consistency checks and official suite ran on the revised code.
