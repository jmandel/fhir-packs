# Task 56: rules fixed before any timing

Written and committed before the first timed request. Nothing here is changed after results are seen;
if something has to change, every server is re-run and `benchmarks/task56.md` says so.

## Servers

| name | what |
|---|---|
| rust-off | `fhirsmith-next` `main` 2d36b83 release build, `--answer-reuse off`, `FHIRSMITH_EXPANSION_ORDER=off`. The Rust reference column. |
| rust-on | same binary, `--answer-reuse on`. Second Rust column. |
| rust-ord | same binary, reuse off, `FHIRSMITH_EXPANSION_ORDER=on`. Shown beside rust-off on expansion cases. |
| js-builtin | FHIRsmith `main` d07b3133 (v1.0.6), built-in providers. Also the oracle. |
| js-sqlite-v2 | FHIRsmith branch engine-1118 2e898cf8, sqlite-v2 engine. |
| termbox | `healthsamurai/termbox:0.10.1-SNAPSHOT` + postgres 18 in Docker, 20 GiB memory limit. |

One server runs at a time, pinned to CPUs 0-2,6-8 (three cores, both threads). The driver is pinned to 3-5,9-11.

## Shared catalog

SNOMED International 20260701, LOINC 2.82, RxNorm 03022026, and packages hl7.fhir.r4.core 4.0.1,
hl7.terminology 7.0.1, hl7.fhir.us.core 6.1.0, hl7.fhir.uv.ips 1.1.0 and 2.0.0, us.cdc.phinvads 0.12.0,
us.nlm.vsac 0.24.0. SNOMED US and UK editions are removed from the Rust and FHIRsmith configurations
because TermBox does not hold them.

## Cases and request lists

The 20 Round 0 cases (LK01-05, VC01-03, SS01, CM01-02, FS01, EX01-08), each over two pool sets:

- `published`: the benchmark's published pools (upstream 78bdffa).
- `generated`: pools drawn with seed `task56-2026-11-19` from the shared catalog (20,000-100,000 inputs
  for most cases; far more than any cache holds).

For each case and pool set the unique requests the upstream builders produce are enumerated, sorted,
shuffled with `random.Random("task56-2026-11-19|<pool>|<case>")`, and cut into two disjoint lists
`L` and `L2`, each of n = min(100, floor(unique/2)) requests. Every server receives exactly these
requests, byte for byte after the base URL, in the same order.

Requests are dropped from the lists before timing (and counted in the report) only when:

1. the oracle capture did not answer within 60 s, or the oracle's per-list cap of 10 minutes ran out; or
2. an input the request names (code system, value set, concept map) is not held by every server that
   is timed on that case (see "inputs held").

## Inputs held

Before timing, for each case and server, every distinct canonical named by the lists (code system
`system`, value set `url`, concept map `url`; implicit `?fhir_vs` / `?fhir_cm` URLs count as their
code system) is probed: held if a search by `url` returns at least one entry, or failing that, if a
request in the list that names it returns HTTP 200. A server that lacks more than 20% of a case's
distinct inputs is excluded from that case and the report says why. Otherwise the requests naming a
missing input are dropped for all servers.

## Oracle and answer check

The oracle is an untimed sequential run of all lists against a freshly started js-builtin.
Every timed response of every server, in every pass and repeat, is compared with the oracle answer
for the same request:

| operation | compared |
|---|---|
| `$expand` | HTTP status; `expansion.total` (absent on one side only is a difference, kind "total omitted"); the rows as (system, code, display). Order is compared when the request has a text `filter`; otherwise rows are compared as a set. |
| `$lookup` | HTTP status; `display` |
| `$validate-code` | HTTP status; `result`; `display` when the oracle returns one |
| `$subsumes` | HTTP status; `outcome` |
| `$translate` | HTTP status; `result`; the set of target (system, code) |
| search (FS01) | HTTP status; `total`; the set of (url, version) on the page |

Each difference gets one kind: status, total, total omitted, row count, codes (complete page),
codes (truncated page: both pages full, totals equal, same count, different members), order, display,
result, targets. A transport error or timeout is its own kind.

Each request has a class from the oracle answer, timed separately:
`full` (200 with content: at least one row / result true / a lookup or subsumes answer / at least one
search entry), `empty` (200 expansion or search with nothing in it), `negative` (200 with
result false), `error` (status 400 or above).

## Timing

Three repeats. In each repeat every server is started fresh, run, and stopped, one after another;
the server order rotates by one each repeat. Within a start the lists run in fixed order (cases in
the order above, published then generated), and for each list:

- pass A, first use: `L`, one client, in order;
- pass B, repeat: `L` again, one client;
- pass C, first use under load: `L2`, 8 clients taking requests from one queue.

Each pass has a 20 s cap; a request has a 20 s timeout. The time of a request is from sending it to
reading the whole body, on a kept-alive connection.

For a case, pass and class, the *common set* is the requests completed in that pass in all three
repeats by every server not marked too slow. A server that completes fewer than 10 requests of a pass
within the cap in any repeat is marked "too slow" for that case and pass, reported with its
requests completed and seconds used, and left out of the common set. The figure for a server is the
median time over the common set in each repeat; the report gives the lowest and highest of the
three medians. Slow requests are described from the same set (how many took over 10x the median,
the slowest one).

Startup time (process start to first 200 on `/metadata`), resident memory after startup and peak
resident memory at the end of the run are recorded per start.

## Verdict (Rust against each other server, per case, pool set and pass, on class `full`)

1. Either server excluded or too slow: stated as such, no winner (too slow is stated as a loss for
   the slow server only with its measured requests and seconds).
2. Either server has any answer difference from the oracle on the common set in any repeat:
   "answers differ (k of N)" with the kinds; the time is shown but nobody wins.
3. Otherwise, if the two min-max ranges overlap: tie.
4. Otherwise the lower range wins; the ratio quoted is slower range midpoint over faster.

The Rust side of the verdict is rust-off. On expansion cases only, if rust-off's sole difference kind
is "codes (truncated page)" or "order" and rust-ord has no difference, the verdict is repeated with
rust-ord and both are shown. rust-on is a second column and never used for the verdict.

A case needs at least 10 requests in the `full` common set to get a verdict; below that it is
reported as "too few requests".
