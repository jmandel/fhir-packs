# Large supplements held on disk and sent with the request: results (task 89)

Follow-up of [RESULTS.md](RESULTS.md) (task 87), same workload ([README.md](README.md)): 363
requests over SNOMED CT International 20260701, LOINC 2.82 and ATC 2026, with synthetic
supplements of 1,000 to 500,000 concepts installed in memory, installed on disk (`LayerStore`)
or sent with the request, the Uzbek LOINC pack, and a no-supplement control for every request.

## Sides and conditions

| | commit | binary SHA-256 |
|---|---|---|
| before | `main` `48bffac` | `f46b37aca3c40bc4ba0510746442d594d916bc60db392cde6c96859b361e18d5` |
| after | `task89-supplement-memory` `4258b59` | `0fd729ac9e1c815066b082d8b26dd1588dac0f8fdc1a795db6952d6e19c9d46f` |

Built with `cargo build --release --locked`. Timing runs as in task 87: one server at a time
under the heavy-work lock, three fresh-start repeats, every request once (*first*) then four
warm passes (the tables give the smallest-largest of the three repeats' warm medians), one
client, answer reuse off unless stated, glibc malloc. Machine: 12 cores, 62 GiB, no swap; load
average 2.1-3.7 at the start of the runs. `before` ran at 16:46, `after` at 17:09; the cells that
looked slower were re-run back to back (below). Ranges that overlap are a tie.

Commands (run from `../.agent-scratch/fhirsmith-next/task89`; `gen.py` regenerates `work/`):

    benchmarks/supplements/gen.py --out work
    benchmarks/supplements/run.py --work work --binary bin/main-48bffac --out runs/final-main-48bffac --repeats 3 --warm 4 --keep-bodies
    benchmarks/supplements/run.py --work work --binary bin/t89-4258b59 --out runs/final-t89-4258b59 --repeats 3 --warm 4 --keep-bodies
    benchmarks/supplements/results_tables.py runs/final-main-48bffac runs/final-t89-4258b59
    WORKDIR=$PWD FRESH=1 benchmarks/supplements/startrss.sh bin/<binary> runs/startrss-<binary>

## Answers

- Workload: **363 of 363** normalised bodies identical to `main`, in every pass of every repeat;
  with the upload index on (5 request-supplied cells, below) 5 of 5.
- R4 replay (3,534 calls, `task86/scripts/replay.sh`, port 19886) against a fresh `main`
  capture: 0 bodies differ, three times: a start that built the replay's v7 store (Uzbek pack),
  a start that found it by the file digest, and the final binary.
- Gate: `cargo test --release --locked --all-targets --no-fail-fast -- --include-ignored` with the
  `editions-t1/fixtures` directories: 277 passed, 0 failed (276 on `main`, plus
  `a_restart_finds_the_store_by_the_file_bytes_without_parsing_the_file`). `cargo clippy --release
  --all-targets -- -D warnings`: clean.

## What an on-disk supplement held in memory before

Start with the workload manifest (`startrss.sh`, three starts each, store already built):

| binary | with the 500k on-disk supplement | without it | the 500k supplement costs |
|---|---|---|---|
| `main` | 1,930-1,932 MiB, 5.00-5.01 s | 455-456 MiB, 1.13-1.18 s | 1,475 MiB, 3.9 s |
| `main` without building the text index at start | 1,748-1,750 MiB, 2.97-3.01 s | 409 MiB, 0.71-0.72 s | 1,339 MiB, 2.3 s |
| after (`4258b59`) | 127 MiB, 0.29-0.30 s | 114 MiB, 0.18 s | 13 MiB, 0.12 s |

So of the 1,475 MiB: about 1,340 MiB was the parsed concept array (`Indexed::installed` put it
back into the resource for the text index and for reads of the whole resource) and about
135 MiB the text index built from it (`TextIndex`: word postings, code keys, node locations);
of the 3.9 s, about 2.3 s parsing the 106 MB file and hashing its serialisation for the store
name, and 1.6 s building the text index.

## Start memory and time

| installed | before | after |
|---|---|---|
| editions, ATC, Uzbek pack (no synthetic supplement) | 116-117 MiB, 0.30 s | 72-73 MiB, 0.12-0.13 s |
| + the synthetic 1k, 5k and 50k supplements | 455-456 MiB, 1.13-1.18 s | 114 MiB, 0.18 s |
| + the 500k SNOMED CT supplement (store built: a later start) | 1,930-1,932 MiB, 5.00-5.01 s | 127 MiB, 0.29-0.30 s |
| every supplement, empty index directory (every store built; one start) | 1,931 MiB, 9.2 s | 2,558 MiB, 12.5 s |

The first start that builds the stores is slower and peaks higher than before (the word index is
built and written as well; glibc keeps the freed memory until the process ends). A store file is
larger: 340 MB for the 500k supplement (v6: 188 MB), of which 106 MB is the resource as indexed.

## Per request

Warm ms, before → after, smallest-largest of three repeats (first use in parentheses where it
changed). The full tables are at the end.

| request | before | after |
|---|---|---|
| SNOMED CT, 500k on disk, `x-review = draft` | 45.6-60.4 (first 271-295) | 47.6-58.5 (first 187-192) |
| SNOMED CT, 500k on disk, `x-review not-in` | 167-170 (first 546-576) | 170-172 (first 484-489) |
| SNOMED CT, 500k on disk, text `grp07` | 51.1-51.3 | 46.9-47.5 |
| SNOMED CT, 500k on disk, text `kv042`, `fracture`, `qqqzzx` | 5.2-5.4, 19.3, 0.4-0.5 | 5.1-5.3, 18.9-19.1, 0.4-0.5 |
| SNOMED CT, 500k on disk, `$lookup`, `$validate-code` | 0.7-1.0, 0.7-0.8 | 0.6-0.9, 0.6-0.8 |
| SNOMED CT, 50k sent with the request, `$lookup` | 398-400 | 245-250 |
| SNOMED CT, 50k sent with the request, `$validate-code` | 400-402 | 245-246 |
| SNOMED CT, 50k sent with the request, `definitionStatusId exists` | 494-497 | 341-344 |
| SNOMED CT, 50k sent with the request, text `grp07` | 552-560 | 401-403 |
| SNOMED CT, 50k sent with the request, decorated page | 409-410 | 253-258 |
| LOINC, 50k sent with the request, `$lookup` | 398-400 | 247-248 |
| SNOMED CT, 500k sent with the request (106 MB), `x-review = draft` | 4,649-4,687 | 2,777-2,811 |
| SNOMED CT, 500k sent with the request, decorated page | 4,506-4,532 | 2,641-2,662 |
| SNOMED CT, 500k sent with the request, text `grp07` | 6,206-6,222 | 4,364-4,388 |
| SNOMED CT, 1k sent with the request, `$lookup` | 7.5-10.5 | 6.5-7.8 |
| LOINC, 1k sent with the request, `$lookup` | 7.3-9.2 | 5.2-7.2 |

With the upload index on (`--reuse off,upload_index=on`, 3 repeats, 3 warm passes): the
repeated 50k `tx-resource` is unchanged (SNOMED CT `$lookup` 125-136 → 126-127 ms,
`$validate-code` 126-136 → 127-129, text 135-145 → 135-136, LOINC `$lookup` 129-143 →
132-136 ms; that path decodes the body and hashes the resource, and builds no index); its
first use 967-1,056 → 805-821 ms (text), 356-396 → 247-333 ms (LOINC `$lookup`); the 500k one,
over the 64 MiB budget and never kept, 5,203-5,553 → 3,101-3,130 ms.

Largest growth of resident memory during one request (peak minus before, any pass; noisy, as in
task 87): 500k sent with the request 4,186 → 2,319 MiB (`x-review = draft`), 3,746 → 2,350 MiB
(decorated page).

Cells marked slower in the full run were re-run back to back (SNOMED CT installed and control
section, 3 repeats, 6 warm passes, `runs/sctinst-*`; ATC section, `runs/atc-*`): what remains
is 0.5-2% on SNOMED CT filters, the no-supplement controls included (`filter-own-eq` control
21.9-22.0 → 22.1-22.2 ms, 500k on disk `exists false` 171-172 → 173-175 ms, 50k on disk
`definitionStatusId exists` 90.2-90.9 → 91.0-92.0 ms). ATC ties.

## What was changed (kept)

1. **Installed supplements on disk (`06b60c7`).** `LayerStore` layout `v7` (the version key is
   in every file name; `v6` files are not read, a `v7` file is built beside them, nothing is
   deleted). Besides the concepts (`facts`) and property values (`prop`), the file holds the
   word index of the supplement's names (`words`: language, word, stem, concept ordinals;
   `codes`: lower-case code, ordinal: the vocabulary `TextIndex` holds for a resource in memory,
   by `facts.ord`), the resource without its concepts and its name languages (`meta`), and the
   resource as indexed (`meta.source`). `Indexed::from_store` keeps in memory only:
   the metadata resource (no `concept`), declared property codes, name languages, the store's
   connection, and, read in the background after open, every concept's code by ordinal (one
   string and an offset table: 4.6 MB of codes and 2 MB of offsets for 500k). Per request,
   and per supplement and edition file, the existing caches: rows read for the page
   (`layer_cache`, request scope) and codes resolved to edition IDs (`edition_ids`, filled
   only for the ordinals a request touches). A text search reads, for each query token, the
   words it starts, the word spelled as its stem and the words with that stem, builds
   `NamePostings` of just those rows (`NamePostings::from_entries`) and asks it for candidates:
   the same candidates as from the whole vocabulary, in the same ordinal order (`facts.ord` is
   the order of first occurrences, as the in-memory ordinals). A REST read or search of the
   supplement, `resolve` and `resources_matching` read the whole resource back from
   `meta.source`.
   Two measured steps on the way: the stem lookup first scanned every word (the query planner
   chose the primary key; `INDEXED BY word_stem` now), text `grp07` 305 → 67 ms; codes by
   ordinal were read by SQL per request, 67 → 45 ms with the in-memory code table.
2. **Start without parsing the file (`06b60c7`).** With a supplement index directory, a
   resource file of 1 MiB or more is read and hashed (SHA-256 of its bytes, no JSON parse).
   When a supplement from such a file is indexed into a store, a link file
   `v7-file-<file digest>.link` names the store. A later start that finds the link, and the
   store it names, opens the store and does not parse the file. The log says so
   (`index found by the file digest; the file is not parsed`).
3. **`Indexed::new` allocates less (`c9fcf65`).** Keys for the declared set and the value index
   are allocated only for a new property or value; resource settings are read once; a concept
   without parents gets no `parents` entry. 50k sent with the request: `Indexed::new`
   169 → 140 ms, freeing the index 85 → 75 ms (instrumented build, not committed).
4. **Facts built on first use (`138c3bc`, `4258b59`).** `Indexed::new` copied every concept
   into a fact map; a request reads a few. The index now keeps each concept's node location
   (and the node it is nested in), the ordinals, parents, the codes that name a concept as their
   parent, and the value index, and builds a fact from its node on first use (one `OnceLock`
   per ordinal), with the same elements, order and added properties (`parent` for nesting,
   `abstract`, `inactive`, `child`). 50k sent with the request: `Indexed::new` 140 → 80 ms,
   freeing it 75 → 21 ms. Installed resources and the bundled tables build all their facts at
   load as before (`with_facts`): built on first use, ATC's first filter went 20 → 59-74 ms and
   its warm filters 19.9 → 21.4 ms (facts scattered among one request's allocations); built at
   load, both tie with `main`. Parents from `parent`/`child` properties are now collected in
   concept order instead of the fact map's (random) order; only membership tests read that
   order. `engine/expand/intersection.rs` reads a fact by ordinal (`fact_at`), its one use of
   the map.

## Why the skip-parse shortcut is safe

What is checked: the SHA-256 of the file's bytes (the whole file, read at start), the link
file of that digest under the index directory, and that the store file the link names exists
and opens. Why that suffices: the same bytes parse to the same JSON value, and loading
transforms it the same way (`manifest::collect`: the versioned-canonical split) in a binary
with the same `INDEX_VERSION`; the link was written by a start that parsed exactly those bytes
and opened (or built) the store named by the digest of the resulting resource, so the store
holds that resource. A changed file has other bytes, so another digest and no link: it is
parsed and gets its own store (test: third start). Not used: mtime and size, which do not
prove the content. A change to the load-time transformation or to the layout must bump
`INDEX_VERSION` (comment at the constant). Not covered: a store file changed by hand, which
the server trusted before as well (stores are content-addressed by name, not verified on
open). A link is written only for a file that is one supplement (not a Bundle, not an input
with an assigned id).

## Request-supplied supplements: what is left, and cache keys

Where the time of a 50k `tx-resource` request goes now (instrumented build, reuse off,
`$lookup`, about 250 ms): decoding the 12 MB body 80 ms, copying the resource out of the
parameters (`Cow::into_owned`) 37 ms, `Indexed::new` 80 ms, freeing the index 21 ms and the
decoded body 20 ms; the lookup itself 0.4 ms. With the upload index hit (126 ms): decoding
80 ms, serialising and hashing the resource for the key 19.5 ms, freeing the body 21 ms.

The upload index's key is unchanged: SHA-256 of the resource's serialisation, and its length
against `upload_cache_bytes`; the budget and its semantics are unchanged. Two different
resources serialise differently, so they never share an entry (up to a SHA-256 collision).

## Tried and dropped

- **Freeing a large request's body and indexes on another thread** (bounded queue of two): 50k
  `$lookup`, reuse off, 361 → 1,102-1,139 ms (glibc's frees from the other thread contend with
  the next request's allocations); with the upload index on 127 → 109 ms. Dropped.
- **Hashing the key while serialising** (`to_writer` into SHA-256, no buffer): 127 → 127-142 ms.
  Dropped.
- **Value index built on first use:** `$lookup` 50k 80 → 74 ms in `Indexed::new`, but a filter
  on a property 288 → 306 ms. Dropped.
- **`text_languages` without an allocation per name:** 80.2 → 79.1 ms of `Indexed::new`. Not
  committed.
- **Hashing the raw bytes of the `tx-resource` value** (not built): the request layer decodes
  the whole body to a `Value` (`decode_parameters`) and keeps no offsets; a raw slice would need
  a second parse with `RawValue`; `read_as_fhirsmith` moves parameters out of a `profile`
  before the resources are indexed; and session snapshots look the index up by the digest of
  the stored serialisation, so raw-byte keys would be a second key space for the same index. At
  most it saves part of the 19.5 ms of a 126 ms cached request.
- **Not copying the resource out of the parameters** (not built): the index needs its own copy
  unless the view takes the resource from the payload, and the engine still reads the payload's
  `tx-resource` entries (`parameter_policy::validate`, batch globals). 37 ms of 250.

## What remains

- A 500k supplement sent with the request costs 2.6-4.4 s and up to 2.3 GiB of growth; it is
  never kept (over the 64 MiB budget, as before). The body decode and the copy remain (at the
  50k rates, about 0.7 s and 0.3 s of it; not measured at 500k).
- The start that builds a store: 12.5 s and 2.6 GiB resident afterwards (was 9.2 s, 1.9 GiB).
- A supplement file under 1 MiB, a supplement in a Bundle, or one with an id assigned by the
  manifest is parsed at every start (its store is still found by the resource digest; a
  1,024-concept supplement is about 0.2 MB).
- A read or search that returns the whole 500k on-disk supplement parses its 106 MB each time
  (before: it cloned the in-memory tree).
- SNOMED CT filter cells 0.5-2% slower warm, controls included (above).

## Not verified

- Concurrent clients; RxNorm, NDC, ICD-11 and CPT editions with supplements; R5 replay; the
  official suites; the JS comparison of task 87 (not re-run).
- Memory growth per request is dominated by allocator reuse (noisy from pass to pass).
- The first start after an upgrade from `v6` was measured only as a start with an empty index
  directory.

## Tables

Generated by `results_tables.py` from `runs/final-main-48bffac` and `runs/final-t89-4258b59`.
Bold: the ranges do not overlap and after is faster; `(slower)`: they do not overlap and after
is slower (see above for the re-runs).

Answers: 363 of 363 requests have the same normalised body digest before and after (every pass of every repeat).

### SNOMED CT International 20260701

Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.

| effect | control | inst 1,000 | inst 50,000 | inst 500,000 | req 1,000 | req 50,000 | req 500,000 |
|---|---|---|---|---|---|---|---|
| decorate | 9.9-10.3 → 9.7-10.1 | 9.4-10.0 → 9.4-9.7 | 9.6-10.1 → 9.6-9.8 | 10.8-11.4 → 10.8-11.0 | **16.4-16.6 → 14.1-14.5** | **409-410 → 253-258** | **4506-4532 → 2641-2662** |
| filter-ext-eq | **0.4-0.5 → 0.4** | 4.0-5.3 → 3.8-6.5 | 8.3-9.6 → 8.7-9.7 | 45.6-60.4 → 47.6-58.5 | 11.0-20.0 → 8.7-12.4 | **431-439 → 268-281** | **4649-4687 → 2777-2811** |
| filter-ext-in | **0.3-0.4 → 0.2-0.3** | 3.6-3.7 → 3.6-3.7 | 7.3-7.4 → 7.2-7.3 | 54.1-54.3 → 54.3-54.9 (slower) | **11.1-11.4 → 8.7-9.1** | **422-425 → 267-269** |  |
| filter-ext-notin | **0.3 → 0.2-0.3** | 7.1-7.6 → 6.9-10.4 | 25.9-28.4 → 25.4-29.9 | 167-170 → 170-172 | 15.7-23.9 → 13.1-19.3 | **466-477 → 311-316** |  |
| filter-ext-exists | **0.3 → 0.2** | 3.4 → 3.3-4.0 | 17.6-17.8 → 17.9-18.2 (slower) | 173-175 → 176-180 (slower) | **11.9-12.0 → 9.6-9.9** | **465-474 → 313-315** |  |
| filter-ext-notexists | **0.3 → 0.2** | 6.9-9.9 → 6.8-11.6 | 21.4-31.2 → 21.5-28.1 | 172-174 → 176-182 (slower) | **15.8-24.7 → 13.2-13.8** | **472-479 → 315-317** |  |
| filter-ext-regex | **0.3 → 0.2** | 3.7-4.1 → 3.6-4.2 | 13.1-13.4 → 13.0-13.3 | 99-102 → 98-102 | **10.1-10.3 → 9.7-10.1** | **438-444 → 371-377** |  |
| filter-own-eq | 22.1-22.3 → 23.4-29.1 (slower) | 39.7-46.1 → 38.9-40.1 | 41.2-49.3 → 41.0-45.1 | 53.5-54.0 → 54.0-55.4 (slower) | **45.5-58.4 → 42.9-44.5** | **443-445 → 289-293** |  |
| filter-own-in | 22.8-28.3 → 22.7-33.8 | 38.6-38.9 → 39.0-43.9 (slower) | 39.8-40.2 → 40.2-40.4 (slower) | 53.4-53.9 → 54.2-55.1 (slower) | **45.6-46.0 → 43.3-43.7** | **442-446 → 289-291** |  |
| filter-own-notin | 36.6-37.4 → 37.1-38.0 | 39.8-40.6 → 40.4-40.5 | 41.3-41.7 → 41.8-42.2 (slower) | 54.8-55.1 → 55.3-55.4 (slower) | **47.1-47.4 → 44.6-45.2** | **445-447 → 290-292** |  |
| filter-own-exists | 41.4-45.4 → 41.8-55.1 | 89.3-89.8 → 90.9-91.9 (slower) | 90.6-91.0 → 91.8-93.0 (slower) | 103-104 → 105-106 (slower) | **96.2-96.4 → 94.8-95.6** | **494-497 → 341-344** |  |
| filter-own-regex | 0.6-0.7 → 0.5-0.7 | 4.8-5.2 → 4.8-5.2 | 5.1-5.3 → 5.2-5.5 | 20.0-20.4 → 20.2-21.0 | **11.4-11.6 → 10.9-11.3** | **440-442 → 371-377** |  |
| text-supp-grp | **0.3-0.4 → 0.3** | 3.0-3.3 → 3.0-3.1 | **8.5-8.6 → 8.1-8.3** | **51.1-51.3 → 46.9-47.5** | **13.6-13.7 → 11.3-11.5** | **552-560 → 401-403** | **6206-6222 → 4364-4388** |
| text-supp-kv | **0.3-0.4 → 0.3** | 0.6-0.8 → 0.6-0.8 | 3.3-3.4 → 3.4-3.6 | 5.2-5.4 → 5.1-5.3 | **11.0 → 8.7-9.0** | **547-553 → 396-413** |  |
| text-both | 6.6-6.9 → 6.6-6.9 | **10.1-10.2 → 10.0** | 11.0-11.2 → 11.1-11.3 | **19.3 → 18.9-19.1** | **20.9-21.1 → 18.2-18.5** | **555-561 → 404-407** |  |
| text-neither | 0.4 → 0.3-0.5 | 0.4-0.5 → 0.4 | 0.4 → 0.4-0.5 | 0.4-0.5 → 0.4-0.5 | **10.6-11.0 → 8.4-10.6** | **545-550 → 392-397** |  |
| text-and-filter | 0.3 → 0.3 | 7.2-7.3 → 7.1-7.5 | 14.6-14.8 → 14.8-15.0 | 61.0-61.1 → 61.0-62.0 | **18.7-18.8 → 16.0-16.3** | **577-582 → 419-425** |  |
| validate-in | 0.6 → 0.6 | 0.6-0.7 → 0.5-0.6 | 0.7-0.8 → 0.6-0.7 | 0.7-0.8 → 0.6-0.8 | **7.4-9.4 → 5.3-6.4** | **400-402 → 245-246** |  |
| validate-out | **0.5 → 0.4-0.5** | **0.5 → 0.4-0.5** | 0.5 → 0.4-0.5 | 0.5 → 0.5 | **7.3-7.4 → 5.0-5.1** | **399-402 → 245-249** |  |
| validate-notin | 0.5 → 0.5 | 0.5-0.7 → 0.5-0.6 | 0.5-0.6 → 0.5-0.6 | 0.5-0.6 → 0.4-0.6 | **7.3-10.8 → 5.2-6.3** | **398-401 → 244-247** |  |
| batch-validate | 12.2-12.4 → 12.2-12.9 | 16.3-16.4 → 16.2-16.5 | 17.7-18.0 → 17.6-17.9 | 18.0-18.1 → 17.8-18.3 | **23.5-24.1 → 21.4-21.6** | **416-418 → 260-265** |  |
| lookup | 0.7-0.8 → 0.6-0.8 | 0.7-0.8 → 0.7-0.9 | 0.7-0.8 → 0.8-0.9 | 0.7-1.0 → 0.6-0.9 | 7.5-10.5 → 6.5-7.8 | **398-400 → 245-250** |  |

### LOINC 2.82

Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.

| effect | control | inst 1,000 | inst 50,000 | req 1,000 | req 50,000 | uz 24,650 |
|---|---|---|---|---|---|---|
| decorate | 9.4-10.8 → 8.2-12.7 | **10.9-13.8 → 7.8-9.3** | 8.6-10.4 → 8.5-8.8 | **14.5-14.7 → 12.3-12.5** | **410-412 → 256-264** |  |
| filter-ext-eq | 0.4-0.5 → 0.4-0.5 | **6.6-7.7 → 5.6-5.7** | 9.5-13.3 → 9.2-10.4 | 12.8-20.7 → 10.8-16.6 | **420-434 → 267-279** |  |
| filter-ext-in | 0.3-0.4 → 0.3 | 6.4-9.7 → 5.3-7.9 | 9.5-11.5 → 9.4-9.7 | **12.9-13.2 → 10.5-10.8** | **419-426 → 267-275** |  |
| filter-ext-notin | 0.3 → 0.2-0.3 | 7.8-8.6 → 6.5-8.1 | 20.8-29.9 → 20.9-23.9 | 14.9-21.3 → 12.7-17.4 | **456-459 → 303-309** |  |
| filter-ext-exists | 0.3 → 0.2-0.3 | 7.3-7.9 → 5.4-7.4 | 19.7-23.8 → 19.8-20.6 | **13.7 → 11.4-11.6** | **458-460 → 301-308** |  |
| filter-ext-notexists | 0.3 → 0.2-0.3 | 7.8-10.9 → 6.4-7.9 | 21.0-21.6 → 21.1-23.6 | **17.4-26.8 → 12.7-15.7** | **459-464 → 302-310** |  |
| filter-ext-regex | 0.2-0.3 → 0.2-0.3 | 7.4-9.0 → 5.7-7.6 | 15.5 → 15.3-18.1 | 12.2-12.5 → 11.9-12.6 | **443-444 → 369-377** |  |
| filter-own-eq | 8.1-8.3 → 8.1 | 15.4-23.3 → 15.3-21.4 | 17.1-22.4 → 17.2-20.5 | 26.5-28.7 → 20.3-28.2 | **421-423 → 266-270** |  |
| filter-own-in | **10.3-15.3 → 8.0-8.1** | 15.4-20.2 → 16.1-17.5 | 17.2-20.1 → 17.1-18.8 | **22.9-27.3 → 20.3-20.4** | **419-422 → 266-270** |  |
| filter-own-notin | 15.8-16.0 → 15.6-16.0 | 19.6-21.7 → 17.0-21.3 | 18.5-22.4 → 18.7-19.5 | 24.3-29.7 → 22.1-26.3 | **422-425 → 266-272** |  |
| filter-own-exists | **12.2-16.1 → 8.3-8.8** | 23.6-25.6 → 18.5-25.3 | 20.7-23.1 → 20.1-23.2 | 26.0-30.9 → 23.3-28.5 | **421-424 → 269-272** |  |
| filter-own-regex | 5.1-5.4 → 5.1-5.2 | 13.3-17.5 → 13.2-15.1 | 14.3-17.4 → 14.5-15.1 | 20.3-24.9 → 19.4-20.6 | **449-451 → 382** |  |
| text-supp-grp | **0.5-0.6 → 0.4-0.5** | 5.6-7.1 → 5.4-7.5 | **10.4-12.3 → 10.1-10.4** | 16.8-20.0 → 14.2-17.3 | **574-581 → 415-420** |  |
| text-supp-kv | **0.3-0.4 → 0.3** | 0.7-0.8 → 0.6-0.8 | 5.5-6.7 → 5.5-6.6 | **12.0-14.4 → 9.5-11.6** | **569-573 → 415-417** |  |
| text-both | 0.3-0.5 → 0.3 | 5.5-6.4 → 5.4-6.4 | 12.3-14.9 → 12.0-13.1 | 17.1-17.5 → 14.5-17.7 | **575-578 → 418-425** |  |
| text-neither | 0.3-0.4 → 0.3 | 0.4 → 0.3-0.5 | 0.4-0.5 → 0.4-0.5 | **12.1-14.3 → 9.3-11.4** | **562-568 → 408-412** |  |
| text-and-filter | 0.3-0.4 → 0.3 | 2.7-3.1 → 2.6-3.6 | 15.9-16.0 → 15.6-18.2 | **14.4-17.8 → 12.0-14.3** | **589-594 → 434-444** |  |
| validate-in | 0.4-0.5 → 0.4 | 0.4-0.5 → 0.4-0.5 | 0.5-0.6 → 0.5-0.6 | **7.2-10.9 → 5.0-6.3** | **398-400 → 247** |  |
| validate-out | 0.4-0.6 → 0.4 | 0.4 → 0.4-0.5 | **0.4-0.5 → 0.4** | **7.3-8.3 → 5.0-6.0** | **398-401 → 245-249** |  |
| validate-notin | 0.4-0.5 → 0.4 | 0.5 → 0.4-0.5 | 0.4-0.5 → 0.4-0.5 | 7.1-9.7 → 4.9-7.3 | **398-401 → 245-249** |  |
| batch-validate | **17.4-21.7 → 13.8-17.2** | 17.6-20.5 → 17.7-20.2 | 18.9 → 19.0-19.2 (slower) | 24.7-29.0 → 22.5-27.1 | **415-422 → 263-267** |  |
| lookup | 0.6-0.7 → 0.5-0.6 | 0.7-0.8 → 0.5-0.7 | 0.7-0.8 → 0.7 | **7.3-9.2 → 5.2-7.2** | **398-400 → 247-248** |  |
| uz-decorate | 8.1-8.4 → 8.0-8.2 |  |  |  |  | 7.9-8.3 → 7.8-8.1 |
| uz-text-supp-grp | 0.4 → 0.4-0.5 |  |  |  |  | **14.8-14.9 → 14.5-14.6** |
| uz-text-both | 24.7-25.6 → 23.9-25.7 |  |  |  |  | 23.9-24.4 → 24.4-25.7 (slower) |
| uz-lookup | 0.7-0.8 → 0.6-0.7 |  |  |  |  | 0.5-0.6 → 0.5 |

### ATC 2026 (package CodeSystem)

Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.

| effect | control | inst 1,000 | inst 5,000 | req 1,000 | req 5,000 |
|---|---|---|---|---|---|
| decorate | 0.9-1.2 → 0.9-1.1 | 1.5-1.8 → 1.1-1.8 | **3.1-3.8 → 2.0-3.0** | **11.1-13.5 → 5.4-8.6** | **38.4-49.0 → 24.9-25.2** |
| filter-ext-eq | **1.1 → 0.8** | 1.0-1.1 → 1.0-1.1 | 2.3-3.1 → 2.4-3.1 | **10.5-10.9 → 5.6-6.7** | **37.8-61.8 → 24.8-29.4** |
| filter-ext-in | 0.6-0.8 → 0.5-0.7 | 0.9-1.5 → 0.9-1.5 | 3.1-3.7 → 2.2-3.4 | **8.5-12.7 → 5.5-7.9** | **38.0-38.8 → 24.9-25.3** |
| filter-ext-notin | 0.5-0.6 → 0.5-0.6 | **3.1-3.3 → 2.5-2.6** | 6.0-8.3 → 5.7-7.9 | **10.2-16.9 → 7.1-9.0** | **39.9-40.1 → 26.3-31.2** |
| filter-ext-exists | 0.6-0.7 → 0.5-0.7 | 1.6-2.3 → 1.3-2.1 | 5.6-8.4 → 4.7-7.8 | **8.0-14.0 → 5.8-6.7** | **39.8-40.5 → 26.6-27.1** |
| filter-ext-notexists | 0.5-0.6 → 0.5-0.6 | 2.2-2.6 → 2.1-2.2 | 6.1-7.9 → 5.5-7.9 | **10.2-17.2 → 8.0-8.4** | **40.1-40.3 → 26.3-27.4** |
| filter-ext-regex | 0.7 → 0.5-0.7 | 1.5-2.2 → 1.4-2.2 | 3.7-5.4 → 3.7-5.0 | 7.9-13.8 → 7.4-9.1 | **39.2-40.1 → 36.3-37.9** |
| filter-own-eq | 20.6-20.8 → 20.1-20.7 | 1.2-1.3 → 1.2 | 2.0-3.2 → 2.0-2.3 | **8.2-14.5 → 5.8-7.5** | **38.2-38.9 → 24.9-26.4** |
| filter-own-in | 28.2-36.4 → 21.0-29.2 | 1.2-2.0 → 1.1-1.9 | 2.0-3.2 → 1.7-2.7 | **8.2-14.1 → 5.7-5.8** | **38.4-38.8 → 25.1-25.6** |
| filter-own-notin | 20.8-21.2 → 20.5-21.1 | **2.5-2.6 → 2.2** | 4.0-5.7 → 3.1-4.4 | **10.1-17.2 → 7.1-9.2** | **39.9-40.7 → 26.3-27.5** |
| filter-own-exists | 21.3-27.5 → 20.6-22.7 | 1.5-2.8 → 1.6-2.3 | 2.7-3.9 → 2.5-3.4 | **8.8-15.4 → 6.2-6.4** | **39.0-39.6 → 25.3-26.6** |
| filter-own-regex | 247-250 → 248-252 | **7.1-7.3 → 7.0** | 8.2-10.2 → 7.8-8.2 | 14.6-22.2 → 13.3-14.7 | **46.8-47.5 → 42.0-42.4** |
| text-supp-grp | 0.4-0.5 → 0.4-0.5 | 1.3-1.6 → 1.1-1.6 | 1.7-2.4 → 1.5-2.2 | 10.3-17.7 → 8.0-10.4 | **49.3-49.6 → 35.0-35.4** |
| text-supp-kv | 0.2-0.3 → 0.3 | 0.3-0.4 → 0.3-0.4 | 0.5-0.6 → 0.4-0.6 | **9.7-13.7 → 7.4-8.2** | **48.4-48.8 → 34.1-35.4** |
| text-both | 0.8-1.1 → 0.8-1.0 | 1.1-1.3 → 0.9-1.3 | 1.5-2.0 → 1.2-1.8 | **13.1-18.4 → 8.0-8.1** | **49.2-49.4 → 35.0-35.3** |
| text-neither | 0.2-0.3 → 0.3 | 0.3 → 0.3 | 0.4 → 0.3-0.4 | **12.2-15.4 → 7.4-9.0** | **48.3-48.7 → 33.7-34.7** |
| text-and-filter | 0.4-0.6 → 0.5-0.6 | 0.6-0.8 → 0.5-0.7 | 1.5-2.5 → 1.4-2.2 | **9.9-17.7 → 7.5-9.0** | **49.6-49.9 → 34.7-35.3** |
| validate-in | 0.2-0.3 → 0.3 | 0.3-0.4 → 0.3-0.4 | **0.4-0.5 → 0.3-0.4** | **7.1-10.9 → 5.6-5.9** | **36.9-37.5 → 23.8-24.0** |
| validate-out | 0.2-0.3 → 0.3 | 0.3 → 0.3-0.4 | 0.4-0.5 → 0.3-0.4 | **8.7-12.5 → 4.9-5.7** | **36.9-37.5 → 23.5-24.4** |
| validate-notin | 0.2-0.3 → 0.2-0.3 | 0.3 → 0.3 | **0.4-0.5 → 0.3-0.4** | **7.2-11.7 → 5.3-6.2** | **36.7-37.7 → 24.1-24.2** |
| batch-validate | 7.1-13.5 → 7.3-9.6 | 13.6-20.2 → 11.0-19.3 | 13.4-21.7 → 11.9-18.3 | 17.8-28.9 → 15.8-19.1 | **47.6-48.3 → 34.9-35.4** |
| lookup | 0.3 → 0.3 | 0.3-0.4 → 0.4 | **0.4-0.5 → 0.4** | 7.2-12.5 → 5.0-7.3 | **37.0-37.1 → 23.5-24.1** |

