# Request traces

A request can ask the server how it computed its answer. The trace comes back with the
response, in the format and place the FHIRsmith sqlite-v2 engine uses
(`fhirsmith-expand-trace/0-draft.3`, its `docs/sqlite-v2-trace.md`), so a viewer of JS traces
can draw this server's. Every span records work this server did, with times measured on this
server. Code: `src/trace.rs`; hooks in `src/engine/expand.rs`, `src/catalog/selection.rs`,
`src/edition.rs` and the request layer in `src/http.rs`.

## Turning traces on

| manifest `trace` (or `FHIRSMITH_TRACE`) | effect |
|---|---|
| `off` (default) | no traces. `_trace` is an ordinary unknown parameter, as before. |
| `request` | a request with `_trace=true` or `_trace=cold` gets its trace with the response. |

`_trace` is read from the query or from a Parameters body (`valueString`, `valueCode` or
`valueBoolean`) and removed from the request, so it is never echoed. Any other value asks for
nothing.

- **`_trace=true`**: the request runs as any other. Where an answer-reuse layer
  (`src/reuse.rs`) answers part of it, the span that consulted the layer says so:
  `cache: "hit"` (or `"miss"`) and `reuseLayer`.
- **`_trace=cold`**: every answer-reuse layer is bypassed for the request (read nor written),
  so the times are what computing the answer costs. `request.cachesBypassed` lists the three
  layers. `request.cachesWarm` lists what stays warm and is not a stored answer: SQLite's and
  the OS's page cache of the edition files, prepared statements of pooled connections, pooled
  connections themselves (a first use opens the file, shown as `opened: true` on the check-out
  span), edition data loaded on first use and kept (rank vectors, text-search language data),
  and catalog indexes built at start.

## Where the trace goes

As JSON text (`valueString`), as JS:

| response | place |
|---|---|
| `ValueSet` with an expansion | extension `http://fhirsmith.org/fhir/StructureDefinition/expansion-trace` on `expansion` |
| `Parameters` (`$lookup`, `$validate-code`, `$subsumes`, `$translate`, batch) | a parameter named `_trace` |
| `OperationOutcome` (an error) | the same extension, on the resource |

Reads, searches and other responses carry none (as JS).

## Cost when off

Every hook is a check of one thread-local flag (`trace::active()`); labels are built only when
a trace is taken, and the SQLite callback is installed on a connection only while a traced
request holds it. Untraced responses are byte-identical with traces enabled or not and to the
binary before traces (checked in `http::tests::traces_only_when_asked_and_enabled_and_cold_bypasses_reuse`,
the replay gate (0 of 3,534 calls differ) and every A/B request below). Measured in task 116
(`../.agent-scratch/fhirsmith-next/task116/ab`): the binary of `main` before traces and this
one with `"trace": "request"`, untraced requests alternated between the two, answer reuse off,
three rounds of 300-500 each: five point requests of 0.35-1.2 ms differ by -6% to +7% with
the sign changing between rounds for the same request, and a 10,000-code expansion
(41-46 ms) by -4% to +3%; no consistent difference (load average 3-8 from other work).

## Spans

`kind` is one of the format's six. What each means here:

| kind | this server | JS sqlite-v2 |
|---|---|---|
| `op` | the request: from the worker taking it to the response resource built (encoding to bytes is outside) | the request |
| `vs` | `expand <url>`: the value set asked for; `import <canonical>`: each imported value set's selection (its members, not a full expansion with rows) | each value set expansion |
| `part` | `include[i]`, or `include[i..j]` when adjacent includes of one edition are paged together as one union | include, exclude, import, `compose via processSelection` |
| `sql` | compiling the compose (resolving the value set, its imports and code systems), resolving listed codes, checking out a pooled reader, choosing text-search languages | compiling, resolving codes, locating |
| `set` | a selection from a code system (`select …`), the set of one filter (`filter …`), intersections (`and: a ∩ b`), probing a selection against a stored closure, ordering and slicing the page, text ranking, membership tests (`test …`, `check …`), dropping repeats and excluded codes | set algebra, stored-set reads, membership |
| `rows` | reading stored orders (`read stored order …`), reading codes of concept ids, reading the facts of the page's codes, building the expansion rows (`build N expansion rows`), reading a code's facts for `$lookup` | page rows, probes, lookup properties |

There are no opaque provider spans: every code system, whether an edition file, a package
CodeSystem or a procedural one (UCUM, BCP 47), is served by this server's own code, and the
spans say what it did. Steps inside edition files are spanned where they are a distinct cost;
code-system resources held in memory have no SQL and few spans.

Exclusion and filter tests of single codes are not spanned one by one: a filter set built
earlier in the request and used again is counted on the enclosing span as
`filterSetsReusedInRequest`.

### Fields

As the format: `node`, `parent`, `label`, `kind`, `system`, `startUs`, `durUs`,
`sqlStatements`, `sqlRows` (including child spans), `setsLoaded`, `setBytes`, `setLoadUs`,
`setCard`, `cache`, `reads`, `sets`, `setsMore`, `error`; `codes`, `total`, `codesAdded` on
`vs` and `part` spans. This server adds:

| field | meaning |
|---|---|
| `path` (on `vs`) | which expansion path ran: `one page per include`, `listed codes by stored ordinals`, `every member of every include, then the page`, `CPT walk` |
| `plan` | the edition's plan for a whole-edition selection (stored walk, RxNorm live-concept ranges) |
| `order` | how a selection was ordered (stored concept order above 4,096, or sorted by stored rank) |
| `reuseLayer` | the answer-reuse layer `cache` refers to |
| `requestMemo` | a filter set built earlier in the same request |
| `opened` | the check-out opened the edition file (first use of a pooled reader) |
| `codesReturned` | on `select` spans: codes on the page the selection returned |
| `includes`, `excludes`, `missing`, `filterSetsReusedInRequest` | counts |

Top level: `engine: "fhirsmith-next (Rust)"`, `mode`, and `summary.spansDropped` (a trace keeps
at most 4,000 spans; later steps stay in the counters of the spans around them).

### Counters

- **`sqlStatements`, `sqlRows`**: counted by a `sqlite3_trace_v2` callback on each edition
  connection the request checked out (statement starts and result rows), attributed to the
  innermost open span. `reads` lists each span's own statements by source.
- **`sources`**: each statement shape, once per database: `db` (the edition's title or name and
  version), `sql` on one line (cut at 160 characters), and `access` from `EXPLAIN QUERY PLAN`,
  read once per shape and database for the life of the process when the reader is returned
  (`primary key`, `rowid`, `rowid range`, an index name, `full-text`, `table-valued function`
  for `json_each`, `full scan`).
- **`setsLoaded`, `setBytes`, `setLoadUs`, `sets`**: stored `ix_set` bitmaps read and decoded
  (property and hierarchy postings, descendant closures), with their bytes, decode time, size
  and name in the JS engine's naming (`descendants(<code>)`, `<property> = <value>`,
  `has <property>`, `refset(<code>)`). Naming a set costs one statement, not counted. Bitmaps
  read elsewhere (regex over property values, reference-set enumeration, RxNorm live ranges,
  closure range pages) are counted only as SQL rows.

### Deviations from the JS format

- `heapDeltaBytes` is `null` on every span and `memory[].heapUsed` is `null`: Rust has no
  garbage-collected heap to sample. `memory[].rss` is the process's resident set at start and
  end (`/proc/self/statm`); `setBytesLive` is `null`.
- `expansionCache` is never set: this server has no whole-expansion cache. Its reuse layers are
  reported per span (`cache`, `reuseLayer`) and `responseReuse` on the root.
- `id` is `null`: there is no ring buffer and no `/traces` endpoint.
- `provider`, `engine`, `handled` are absent (no other providers); `versions` lists the edition
  versions checked out.
- The root span starts when a worker takes the request; time queued before that, and encoding
  the response, are outside the trace.
