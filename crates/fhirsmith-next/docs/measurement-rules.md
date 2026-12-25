# Measurement rules

These rules govern any speed claim made for this server against the Health
Samurai tx-benchmark cases or against another terminology server. A number
that was not produced under them is not quoted as a result.

## Rules

1. **Reuse is declared.** The server has six layers that store a computed
   answer and return it when the same request comes again (`src/reuse.rs`).
   Each has a switch and counters. Every reported time says whether the layers
   were on, and with them on, what share of requests was served from a layer.
   The headline number for a case is the one with every layer off.
2. **Requests must not repeat inside a layer's capacity.** The published pools
   have 141 to 6,576 entries; the largest layer holds 128 lists. A claim about
   computing answers is measured on a pool with at least ten times as many
   distinct requests as the largest layer that could serve the case, or with
   the layers off, and preferably both.
3. **Controls run on the same machine, in the same session, with the same
   driver.** Published numbers from another machine are shown as context and
   never compared.
4. **Answers are checked while they are timed.** Every response is classed as
   full, empty, negative or error, and each class is counted and timed
   separately. A sample of each pool is answered beforehand at low load; during
   timing, responses to those requests must have the same digest.
5. **Speed is compared only where answers agree.** The table reports, per case,
   how often each control returned the same content as this server for the
   same request.
6. **Three repeats at least, shown as smallest–largest.** Ranges that overlap
   are a tie. No repeat is discarded or re-taken; a cell that failed is
   reported as failed.
7. **The table is generated.** `tools/measure/table.py` writes it from the raw
   records; no number is typed by hand.
8. **Conditions are recorded.** CPU pinning of server and load generator,
   allocator, binary digest, pool digests, upstream script commit, load average
   before each cell, cell length. A run made while other work used the machine
   is labelled provisional.
9. **Memory and startup are part of the result**: resident memory after
   loading, peak resident memory by the end of the run, time to first answer.
10. **The held-out pools are not for tuning.** See below.
11. **The server is not changed to suit a measurement workload.** A change
    motivated by these pools needs a reason that holds for real traffic.

## Switches

Order of precedence, lowest first: the manifest object `answer_reuse`, the
environment variable `FHIRSMITH_ANSWER_REUSE`, the option `--answer-reuse`.
A value is `on`, `off`, or a list such as `off,filter_sets=on`.

| Layer | Stores | Capacity |
|---|---|---|
| `listed_ordinals` | which codes of an installed enumerated ValueSet exist in an edition | 128 lists |
| `filter_sets` | the concept set selected by one native filter | 128 |
| `upload_index` | the compiled index of a client-supplied resource | by content digest |

A layer that is off computes each answer with the same code and stores
nothing. `GET /metrics/answer-reuse` returns hits, misses, stores, evictions
and bypassed requests per layer; the same counts are printed at shutdown. The
test `answers_are_byte_identical_with_reuse_on_and_off` asks every kind of
request twice on servers with each layer on and off and requires identical
bytes. Indexes built over an immutable edition are not answer reuse and have
no switch.

## Workloads

`tools/generate_workload.py --manifest M --seed S --out DIR` draws request
pools from the installed editions and packages and writes them in the upstream
k6 layout, so the unmodified upstream case scripts run on them (checked:
all 20 run; the upstream `has match`/`has contains` checks fail on a handful
of CM02 and EX04 entries whose correct answer is empty). `POOLS.json` in the
output records the seed, the generator digest, the digest of each pool and,
per case, distinct requests against the ten-times target.

Two sets exist; their manifests are in `benchmarks/workloads/`:

- **nonrepeating** (seed `round0-nonrepeating-2026-11-18`): used for the
  measured table.
- **heldout** (seed `round0-heldout-2026-11-18`): written once, read-only, and
  **never used to tune or debug the server**. It is run only to confirm a
  result already obtained on the other set, and each use is recorded here.
  Uses so far: none (no request from it has been sent to any server).

Limits of both sets, which come from the installed content:

- LK03 has 41,182 distinct package codes; ten times the response layer (since removed) would
  need 81,920. Both sets therefore contain all of them and are identical for
  this case.
- EX04 has 54 installed VSAC value sets of 1,024 or more
  SNOMED/LOINC/RxNorm concepts (the size the `listed_ordinals` layer stores);
  the target was 1,280. The pool adds about 1,200 smaller value sets.
- CM02 has 644 entries, all there are.
- The held-out set is a separate draw from the same content, not different
  content. `benchmarks/workloads/overlap.json` gives the overlap per pool: from
  under 1% (subsumption pairs) to 78% (RxNorm codes) and 100% (LK03, CM02).

## Running it

    tools/measure/run_matrix.py --work DIR --manifest M --rust-binary B \
        --pools published=UPSTREAM/k6/pools nonrepeating=POOLS \
        --servers rust-off,rust-on,js-builtin,js-sqlite-v2,termbox \
        --repeats 3 --clients 50 --seconds 15 --label "clean: nothing else running"
    tools/measure/table.py --work DIR --out benchmarks/measured-round0

The driver copies the upstream k6 scripts, verifies them against upstream by
digest, and wraps each case so that the request builder is the upstream one
(`tools/measure/checked.js`). It holds `~/hobby/.agent-scratch/MEASURE.lock`
during every cell, starts one server at a time, and never repeats a finished
cell: running the command again fills in only what is missing.

## Controls and their differences

- **JS FHIRsmith built-in**: main at 1084d1eb (v1.0.5), classic providers.
  SNOMED UK is edition 20261021 rather than 20230412.
- **JS FHIRsmith sqlite-v2**: engine branch at 2e898cf8 (v1.0.4), reading the
  same edition files as the Rust server.
- Both JS servers: one Node 24 process, upstream benchmark configuration except
  `internalLimit`/`externalLimit` (the upstream values stop the server from
  starting, so code defaults apply). Their expansion cache (1,000 entries,
  stores expansions that took 250 ms or more) has no off switch and is on.
- **TermBox**: `healthsamurai/termbox:0.10.1-SNAPSHOT` with PostgreSQL 18 in
  Docker, pinned to the same CPUs as the other servers, memory limit 20 GB.
  Loaded: the seven packages, SNOMED International 20260701, LOINC 2.82, RxNorm
  03022026. SNOMED US and UK are not loaded (disk space). It runs under the
  shared evaluation licence from HealthSamurai/samurai-skills; whether numbers
  obtained under that licence may be published is for the repository owner to
  decide before this table leaves the repository.
- The Rust server runs with jemalloc preloaded, as in earlier runs.
