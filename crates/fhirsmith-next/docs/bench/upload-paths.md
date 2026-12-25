# Stored expansion uploads, 13 December 2026

The [reconstructed Publisher POST](server-quality.md#reconstructing-the-large-upload)
contains 24,831,763 bytes from three medication ValueSets in
`us.nlm.vsac#0.19.0`. The original traffic body was unavailable.
The new Rust code shares flat stored rows through selection and filtering.
A row with children still needs an annotation without those children, so the
selection shares a separate copy of that annotation. The original tree remains
available to reconstruct hierarchy. This adds no startup index or worker cache.

## Three paired runs

Medians with min–max in parentheses. RSS is the sampled peak above the
start of each request, in MiB. CPU is server process time across threads.
The child request reads ten rows by canonical URL and version without
resending the upload.

| Request | Build | Wall ms | CPU ms | Added RSS MiB |
|---|---|---:|---:|---:|
| First POST | `ffc3ae6` | 603 (602–638) | 598 (598–631) | 377 (374–380) |
| First POST | Shared rows | 441 (440–467) | 438 (438–462) | 271 (271–274) |
| Repeat POST | `ffc3ae6` | 451 (446–456) | 450 (450–458) | 131 (115–133) |
| Repeat POST | Shared rows | 339 (329–363) | 341 (326–360) | 111 (98–114) |
| Child GET | `ffc3ae6` | 50.1 (49.5–53.7) | 49.6 (49.1–53.1) | <1 |
| Child GET | Shared rows | 8.6 (7.6–8.9) | 8.3 (7.4–8.6) | <1 |

The first POST used 27% less CPU and 28% less incremental RSS. Across the
whole session the largest sampled increase over pre-upload RSS went from
495–508 to 372–385 MiB. Allocator reuse makes the repeat's incremental
measurement sensitive to what preceded it. Sampling can miss short peaks.
The series measures sequential requests on loopback. It does not establish
a concurrency limit or predict a slow client's network time.

Both POSTs returned 1,000 rows. All three responses matched the baseline
after removing only the expansion identifier and timestamp and canonicalizing
JSON object keys. The POST also matched the saved JavaScript response from
`459edea1` (normalized SHA-256
`6d30e04b1e6ea7e5202f8f6df72b1958ab6795fdd3af2b4ec9994245552d5012`).
Every session held three resources throughout. A separate SQLite restart
test with no installed resources confirmed that a fresh session received
422, the original session retrieved the same child page after restart and
the closed session received 404 on both builds.

## Reproduction

Use the [traffic probe configuration](server-quality.md), including the
same editions, in-memory sessions and R4 endpoint. Run a fresh release
process for each sample, pinned to CPUs 0–2 with `--answer-reuse off`.
Wait for metadata and idle, then run the [driver](../../tools/measure/upload_paths.py)
on CPU 4. The driver polls Linux process RSS and anonymous RSS about every
5 ms. It excludes payload construction, session control and response digest
calculation from the request timings.

```sh
taskset -c 4 python3 tools/measure/upload_paths.py --pid "$pid" > "$run/base-0.jsonl"
# For each subsequent process, including new baseline samples
taskset -c 4 python3 tools/measure/upload_paths.py --pid "$pid" \
  --reference "$run/base-0.jsonl" > "$run/$name.jsonl"
```

The [local run](../../../.agent-scratch/fhirsmith-next/runs/upload-parity-ffc3ae6/)
contains the manifest, orchestration scripts, per-run hashes and samples in
`paired/`. The order was base/new, new/base, base/new. A low-priority
single-job build ran in the background. All answer reuse counters showed
zero hits. See also the [installed VSAC and ordering investigation](../review/expansion-parity-20261213.md).
