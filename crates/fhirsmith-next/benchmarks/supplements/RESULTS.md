# Supplements in expansion, filters, text, validation and lookup: results (task 87)

The workload is described in [README.md](README.md): 363 requests over SNOMED CT International
20260701, LOINC 2.82 and the ATC 2026 package CodeSystem, with synthetic supplements of 1,000 to
500,000 concepts installed in memory, installed on disk (`LayerStore`) or sent with the request,
the real Uzbek LOINC language pack, and a no-supplement control for every request.

## Sides and conditions

| | commit | binary SHA-256 |
|---|---|---|
| before | `main` `0cfbe78` | `f8f9473abbe435cd87f20b5b5ceb97400a1e4d598d1aac261a5496917a5bb740` |
| after | `task87-supplements` `7e63538` | `3de02112c3005b5882e11e83bac556cd081a05e626cb38674f424ded9bd9f639` |

Both binaries were built with `cargo build --release --locked` from those commits. Every timing
run: one server at a time, the heavy-work lock held for the whole run, three fresh-start repeats,
each sending every request once (*first*) and then four more passes (*warm*: the median of a
repeat's warm passes; the tables give the smallest-largest of the three repeats), one client,
sequential, answer reuse off (`--answer-reuse off`) unless stated, glibc malloc (jemalloc not
preloaded). Machine: 12 cores, 62 GiB, no swap; an unrelated long-running process (`bun`, about
one core) ran throughout, on both sides alike; load average 2.0-4.0 at the start of the runs.
Ranges that overlap are a tie.

Commands (scripts in this directory, run from `../.agent-scratch/fhirsmith-next/task87`):

    benchmarks/supplements/gen.py --out work
    benchmarks/supplements/run.py --work work --binary bin/main-0cfbe78 --out runs/final-main-0cfbe78 --repeats 3 --warm 4 --keep-bodies
    benchmarks/supplements/run.py --work work --binary bin/t87-7e63538 --out runs/final-t87-7e63538 --repeats 3 --warm 4 --keep-bodies
    benchmarks/supplements/results_tables.py runs/final-main-0cfbe78 runs/final-t87-7e63538

## Answers

The answers of `main` are the oracle: every request's normalised body (expansion identifier and
timestamp, uuids and timings removed; order, totals, `used-supplement`, `valueset-unclosed` and
everything else kept) has one digest, the same in every pass of every repeat, and the same on
both sides: **363 of 363**. The same holds with the upload index on (205 request-supplied and
control requests; checked on an intermediate build of the same change, `t87-ids3`, which differs
from the tip only in `7e63538`). A new test, `tests/supplement_filters.rs`, states the meaning of a supplement
property filter over an edition (union with the edition's own values, negative filters
complementing it) and checks it for all three supply modes; it passes on `main` and on the branch.

## In plain terms

Warm, before → after (the tip run; first use is in the tables' source records):

- SNOMED CT, filter on a property the edition also has (`definitionStatusId exists`), 1k installed supplement: 1,362-1,370 ms → 92 ms (control without the supplement: 43-58 ms).
- SNOMED CT, `definitionStatusId = 900000000000073002` with a 1k installed supplement: 396-398 ms → 39-45 ms (control 23 ms).
- SNOMED CT, `x-review not-in approved,draft` (a property only the supplement has), 1k installed: 293-295 ms → 7-9 ms; 50k on disk: 325-333 ms → 21-24 ms; 500k on disk: 692-700 ms → 170-173 ms.
- SNOMED CT, `x-review exists true`, 500k on disk: 1,217-1,219 ms → 175-177 ms.
- LOINC, `ORDER_OBS = Both` with a 1k installed supplement: 119-120 ms → 20-23 ms (control 8.3 ms).
- LOINC, `x-review not-in` with a 50k on-disk supplement: 237-243 ms → 21-36 ms.
- SNOMED CT text filter matching base names and supplement designations (`fracture`, nl), 1k installed: 12.8-13.1 ms → 10.0-10.1 ms (control 6.5 ms); `grp07` (supplement designations only), 500k on disk: 61.8-62.6 → 50.7-51.8 ms.
- Request-supplied supplements: the filter itself got as much faster (SNOMED CT `definitionStatusId exists`, 50k: 1,765-1,783 → 493-498 ms), but each request still decodes and indexes the supplement: a 50k-concept `tx-resource` costs about 400 ms per request with reuse off whatever the request (lookup 395-404 ms, against 0.5 ms without it), about 128 ms with the upload index on, and a 500k one 4.5-6.3 s.
- Validation, lookup, decoration and ATC (a package CodeSystem): unchanged (they do not take the changed path, or were already 1-20 ms; `$batch-validate-code` of 200 codes with a 1k installed supplement 15.7-15.9 → 15.5-15.9 ms).
- First use after start: no request is slower beyond 10% and 1 ms; the first filter over the 500k on-disk supplement (`not-in`), which resolves its matching concepts to edition IDs once, went 691-704 → 542-562 ms.
- Three warm cells were flagged slower in the full run: LOINC `text-supp-grp` and `text-both` with the 1k installed supplement (about 5.4 → 7-8 ms) and `loinc-req-1000-lookup`, which does not reach the changed code. A run of the LOINC section alone on both binaries, back to back (3 repeats, 6 warm passes, `runs/loinc-*`), gives ties on all three (5.3-5.5 vs 5.2-5.3, 5.3-5.4 vs 5.4-5.5, 7.3-7.5 vs 7.2-7.4 ms), as do the LOINC controls, which also drifted in the full run.

Peak memory: the per-request growth of the filter cases that materialised whole selections fell
(LOINC `ORDER_OBS not-in`, 50k request-supplied: 431 → 4 MiB; SNOMED CT
`definitionStatusId exists`, 1k installed: 97 → 14 MiB); start-up memory is the same
(1,928-1,932 MiB with every synthetic supplement installed, ready in 5.0-5.3 s).

## What was changed, and what was tried

1. **Selections in edition IDs (kept: `fada620`, `7e63538`).** When a supplement takes part in a
   selection of a native edition (a filter on a property it declares, or a text filter its
   designations match), `View::page` combined the edition's part and each supplement's part as
   code strings in hash sets: an edition-owned property or a complement asked the edition for
   every matching code (`usize::MAX`) as strings, and every candidate was then looked up again by
   code (`filter_codes`) to test the native filters. `edition_overlay_page` makes the same
   selection with the edition's local IDs: the edition's parts come from `selection_ids` (the
   same order `page_in_language` gives), supplement codes become IDs (`Indexed::edition_members`,
   by ordinal, filled once per supplement and edition file; `LayerStore::positive_ords`), native
   filters are tested by ID (`Edition::id_filter`, the rule of `filter_codes`, including SNOMED
   CT's active-only whole system), and only the returned page is read back as codes. Codes that
   are not concepts as written (expressions, aliases, unknown codes) keep their code. CPT, alias
   listings and post-coordinated whole systems still use the general path, which is unchanged.
   The order of every answer is the old order (edition order of the driving selection, then
   supplement-only codes in supplement order).

   Variants measured on the way (one repeat, two warm passes; not committed):
   - resolving the supplement's codes by SQL on every request: 5-15x faster almost everywhere,
     but the 500k on-disk supplement's `not-in` went from 690 to 958 ms, because 475k codes were
     looked up each time. Replaced by the per-supplement cache by ordinal: 958 → 171 ms.
   - building that cache for the whole supplement at its first use: request-supplied 50k
     supplements paid 40-50 ms more per request (403 → 456 ms, `filter-own-eq`). Replaced by
     filling only the ordinals a request touches: back to 443 ms.
   - The cache moved the 500k supplement's resolution to its first use: first `not-in` after start
     691-704 → 810-854 ms. `7e63538` resolves a share above an eighth of the edition (or of the
     supplement) with one scan instead of a probe per code: 541-544 ms. A fixed threshold (4,096
     ordinals) made the next first use slower (`x-review in`, 105 → 157 ms); the relative one does
     not (105-108 ms).
2. **Text search with supplement hits.** No separate change: such pages now go through the
   ID path above, which makes them a little faster (SNOMED CT 500k on disk, `grp07`:
   61.8-62.6 → 50.5-51.7 ms) without changing their order. The order is edition rank for the
   edition's hits followed by supplement-only hits in supplement order; that is current behaviour
   and the oracle for this task, so it was kept (see *Left unchanged*).
3. **`layer_matches` re-reading layer rows per filter per code.** Not changed. The workload's
   value sets have one supplement filter, so a row is read once per code. The supplement costs a
   200-code `$batch-validate-code` 4-6 ms (SNOMED CT: 11.6-11.8 ms control, 15.5-17.3 ms with a
   1k-500k installed supplement); a single `$validate-code` is 0.4-0.7 ms either way.
4. **Per-system exceptions in `split_filters`.** Not changed. They decide which filters on a
   property a supplement also declares stay with a registry (UCUM `canonical`, MIME, M49, BCP 47)
   instead of being unioned with the supplement, so they encode answer semantics, not ownership;
   moving them into the providers would be a relabelling with no measurable effect, and the
   workload has no case that reaches them.
5. **Request-supplied supplements.** The upload index (`upload_index`) already covers a
   repeated identical `tx-resource`: the compiled index is kept by content digest (64 MiB, 128
   entries by default; manifest `upload_cache_bytes`). Measured with only that layer on
   (`--reuse off,upload_index=on`, 3 repeats, 3 warm passes):

   | 50k-concept `tx-resource` (12 MB request) | reuse off | upload index on |
   |---|---|---|
   | SNOMED CT `$lookup` | 401-404 ms | 127-130 ms |
   | SNOMED CT `$validate-code` | 402-404 ms | 127-131 ms |
   | SNOMED CT `$expand` text `grp07` | 561-568 ms | 137-142 ms |
   | LOINC `$lookup` | 401-404 ms | 130 ms |
   | 500k-concept `tx-resource` (106 MB), `$expand` `x-review = draft` | 4,751-4,785 ms | 5,031-5,050 ms (not cached: larger than the 64 MiB budget) |

   With the cache on, a profile of the repeated 50k `$lookup` puts about half of the remaining
   126 ms in decoding the 12 MB body and about a fifth in serialising the resource again and
   hashing it for the cache key; with it off, most of the 400 ms is `Indexed::new` copying every
   concept into its fact map and freeing the decoded JSON, with glibc malloc and free about half
   of the samples. Not changed: hashing the raw bytes of the `tx-resource` would save the
   re-serialisation (about 25 ms), and the index copy is a larger redesign of `Indexed`.
6. **Overlay files in the shared format.** Proposal only: [FORMAT-COMPAT.md, Supplement
   overlays](../../FORMAT-COMPAT.md#supplement-overlays-proposal-task-87-not-built).

## Tables

Generated by `results_tables.py` from `runs/final-main-0cfbe78` and `runs/final-t87-7e63538`. Bold: the ranges do not overlap and after is faster; `(slower)`: they do not overlap and after is slower (see above for the re-run of those).

Answers: 363 of 363 requests have the same normalised body digest before and after (every pass of every repeat).

### SNOMED CT International 20260701

Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.

| effect | control | inst 1,000 | inst 50,000 | inst 500,000 | req 1,000 | req 50,000 | req 500,000 |
|---|---|---|---|---|---|---|---|
| decorate | 9.7 → 9.6-9.7 | 9.1-9.2 → 9.1-9.2 | 9.3-9.5 → 9.3-9.8 | 10.6-11.0 → 10.5-10.6 | 16.1-16.5 → 16.1-16.6 | 409-412 → 406-410 | **4555-4570 → 4463-4484** |
| filter-ext-eq | 0.3-0.4 → 0.3-0.4 | 4.3-6.0 → 3.7-5.0 | **30.7-42.4 → 6.7-8.6** | **277-295 → 44.7-62.0** | 10.9-13.0 → 10.7-11.0 | **429-450 → 415-423** | **4751-4785 → 4634-4668** |
| filter-ext-in | 0.2-0.3 → 0.2-0.3 | **3.9-4.1 → 3.3-3.4** | **36.9-37.5 → 7.1** | **323-328 → 53.9-54.7** | **11.2-11.3 → 10.9-11.0** | **432 → 419-423** |  |
| filter-ext-notin | 0.2-0.3 → 0.2-0.3 | **293-295 → 6.8-9.4** | **325-333 → 21.2-23.9** | **692-700 → 170-173** | **295-302 → 15.4-15.8** | **708-717 → 468-471** |  |
| filter-ext-exists | 0.2-0.3 → 0.2-0.3 | **5.7-6.2 → 3.3** | **109-110 → 17.6-17.9** | **1217-1219 → 175-177** | **12.6-12.7 → 11.6-11.8** | **494-499 → 467-469** |  |
| filter-ext-notexists | 0.2-0.3 → 0.2-0.3 | **290-294 → 6.8-9.2** | **326-332 → 23.6-32.3** | **705-716 → 175-177** | **297-298 → 15.4-15.8** | **713-716 → 469-470** |  |
| filter-ext-regex | 0.2-0.3 → 0.2-0.3 | **3.8-4.5 → 3.5-3.7** | **31.9-32.0 → 12.8-13.1** | **413-415 → 99-101** | 10.1-10.3 → 9.8-10.3 | **443-447 → 436-439** |  |
| filter-own-eq | 23.0-23.3 → 23.2-23.3 | **396-398 → 38.8-44.9** | **406-413 → 40.6-45.8** | **499-505 → 54.4-54.7** | **402-405 → 46.0-49.5** | **804-807 → 441-443** |  |
| filter-own-in | 23.1-35.9 → 23.3-26.2 | **404-415 → 38.8-39.3** | **408-411 → 40.6-41.1** | **498-500 → 54.3-54.8** | **402-406 → 46.1-46.7** | **805-807 → 441-445** |  |
| filter-own-notin | **38.1-38.3 → 37.6-37.9** | **466-468 → 40.5-41.1** | **470-476 → 42.2-42.9** | **515-516 → 55.2-55.9** | **472 → 47.6-48.2** | **866-870 → 442-444** |  |
| filter-own-exists | 43.0-57.7 → 43.1-43.4 | **1362-1370 → 91.7-91.9** | **1372-1391 → 92.2-93.6** | **1408-1422 → 105-106** | **1360-1375 → 97.5-98.8** | **1765-1783 → 494-495** |  |
| filter-own-regex | 0.6-0.7 → 0.6 | **5.0-5.2 → 4.7-4.9** | **18.1-18.6 → 4.9-5.0** | **132-136 → 20.0-20.3** | 11.2-11.7 → 11.0-11.5 | **445-450 → 437-443** |  |
| text-supp-grp | **0.3-0.5 → 0.3** | 2.9-3.1 → 2.9-3.1 | **10.2 → 8.5-8.6** | **61.8-62.6 → 50.7-51.8** | 13.5-13.6 → 13.4-14.2 | **561-568 → 554-555** | **6266-6303 → 6168-6214** |
| text-supp-kv | 0.3-0.4 → 0.3 | **0.5-0.6 → 0.4-0.5** | 3.3-3.5 → 3.2-3.4 | **5.4 → 5.0-5.3** | 11.1-11.2 → 10.8-11.3 | **551-560 → 547-551** |  |
| text-both | 6.5 → 6.4-6.5 | **12.8-13.1 → 10.0-10.1** | **14.3-14.4 → 11.2-11.4** | **23.0-23.1 → 19.3-19.4** | **24.0-24.1 → 21.0-21.4** | **560-571 → 554-556** |  |
| text-neither | 0.3-0.4 → 0.3-0.4 | 0.4-0.5 → 0.3-0.5 | 0.4 → 0.4-0.5 | 0.4-0.5 → 0.4-0.5 | 10.7-11.2 → 10.6-10.9 | **552-554 → 545-551** |  |
| text-and-filter | 0.3-0.4 → 0.2-0.3 | **10.5-10.9 → 7.1-7.2** | **41.3-42.1 → 14.7-14.9** | **287-292 → 61.0-61.5** | **21.7-22.0 → 18.5-19.0** | **583-593 → 573-574** |  |
| validate-in | 0.4-0.5 → 0.4-0.5 | 0.5-0.6 → 0.5 | 0.6-0.7 → 0.5-0.8 | 0.5-0.6 → 0.5-0.7 | 7.2-7.5 → 7.2-8.1 | **402-404 → 395-400** |  |
| validate-out | 0.3-0.4 → 0.3-0.4 | 0.4 → 0.3-0.4 | 0.3-0.4 → 0.4 | 0.4 → 0.3-0.4 | 7.1-7.2 → 7.2-7.3 | **400-404 → 396-397** |  |
| validate-notin | 0.3-0.4 → 0.3-0.4 | 0.4 → 0.3-0.5 | 0.3-0.4 → 0.3-0.6 | 0.4 → 0.3-0.4 | 7.2-11.1 → 7.1-7.7 | **401-405 → 395-398** |  |
| batch-validate | 11.7 → 11.6-11.8 | 15.7-15.9 → 15.5-15.9 | 17.2-17.4 → 17.1-17.2 | 17.3-17.4 → 17.2-17.6 | **23.0-23.1 → 22.9** | **418-423 → 411-414** |  |
| lookup | 0.5-0.6 → 0.4-0.6 | 0.6-0.7 → 0.5-0.7 | 0.6-0.8 → 0.6 | 0.6-0.7 → 0.5-0.7 | 7.3-10.9 → 7.2-9.2 | **401-404 → 395-397** |  |

### LOINC 2.82

Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.

| effect | control | inst 1,000 | inst 50,000 | req 1,000 | req 50,000 | uz 24,650 |
|---|---|---|---|---|---|---|
| decorate | 8.3-8.7 → 8.3-8.9 | 7.9-14.7 → 8.5-13.8 | 8.6-11.2 → 8.9-10.4 | 14.8-14.9 → 14.6-15.2 | **412-419 → 406-408** |  |
| filter-ext-eq | 0.5-0.6 → 0.5-0.6 | 6.3-8.6 → 5.8-7.5 | **29.8-30.2 → 10.3-16.1** | 13.0-18.2 → 13.1-23.6 | 428 → 436-439 (slower) |  |
| filter-ext-in | 0.3 → 0.3-0.4 | 6.0-9.7 → 6.4-9.6 | **35.7-39.8 → 9.8-12.6** | 13.1-13.3 → 13.1-13.5 | **433-435 → 418-422** |  |
| filter-ext-notin | 0.2-0.3 → 0.2-0.3 | **209-213 → 8.4-9.1** | **237-243 → 21.4-35.5** | **211-217 → 16.4-27.0** | **622-625 → 456-459** |  |
| filter-ext-exists | 0.2 → 0.2-0.3 | 7.8-11.1 → 6.4-9.5 | **99-102 → 20.0-23.3** | **14.4-14.6 → 13.7-14.0** | **484-488 → 454-457** |  |
| filter-ext-notexists | 0.2 → 0.2-0.3 | **202-209 → 7.7-9.4** | **235-240 → 24.8-31.2** | **209-211 → 17.1-25.7** | **621-622 → 456-459** |  |
| filter-ext-regex | 0.2 → 0.2-0.3 | 6.3-9.9 → 7.7-9.7 | **33.6-34.0 → 15.6-19.1** | 12.2-12.4 → 12.1-12.4 | **446-448 → 441-443** |  |
| filter-own-eq | 8.3 → 8.4-8.5 (slower) | **119-120 → 20.0-23.2** | **127-129 → 18.2-25.5** | **126-127 → 27.5-32.7** | **525-526 → 418-425** |  |
| filter-own-in | 8.5-13.4 → 8.3-12.8 | **122-142 → 22.2-23.5** | **128-133 → 17.8-19.5** | **126-128 → 22.9-25.9** | **525-528 → 419-420** |  |
| filter-own-notin | 16.2-16.3 → 16.0-16.2 | **255-256 → 21.2-25.3** | **260-261 → 19.5-25.2** | **261-262 → 24.7-30.0** | **659-660 → 419-424** |  |
| filter-own-exists | 9.8-11.8 → 8.7-14.6 | **207-212 → 23.0-28.7** | **213-215 → 21.8-25.4** | **217 → 26.1-26.8** | **615-619 → 420-421** |  |
| filter-own-regex | 5.2-5.3 → 5.4-5.6 (slower) | **116-117 → 18.2-20.1** | **125-126 → 14.8-17.8** | **124 → 20.1-24.6** | **554-555 → 448-451** |  |
| text-supp-grp | 0.4-0.5 → 0.5-0.6 | 5.4-5.8 → 6.9-7.9 (slower) | 11.9-12.0 → 10.7-12.1 | 16.6-17.1 → 16.7-17.3 | **579-585 → 573-576** |  |
| text-supp-kv | 0.3 → 0.3-0.4 | 0.6-0.7 → 0.8-0.9 (slower) | 5.6 → 5.8-8.1 (slower) | 11.9-12.2 → 11.9-14.8 | 570-580 → 571-573 |  |
| text-both | 0.3 → 0.3 | 5.4-5.5 → 6.6-8.4 (slower) | **14.0 → 12.6-13.7** | 17.0-17.5 → 16.9-18.3 | **582-587 → 575-578** |  |
| text-neither | 0.3 → 0.3 | 0.3-0.4 → 0.5 (slower) | 0.4-0.5 → 0.5 | 11.6-11.8 → 11.5-17.7 | 566-576 → 566-568 |  |
| text-and-filter | 0.3 → 0.3 | 3.0 → 3.3-4.2 (slower) | **32.9-33.1 → 16.1-17.6** | 14.6-14.8 → 14.5-15.6 | **598-602 → 590-592** |  |
| validate-in | 0.3-0.4 → 0.3-0.4 | 0.4 → 0.5-0.6 (slower) | 0.5 → 0.6 (slower) | 7.2-7.5 → 7.4-10.9 | **400-404 → 396-400** |  |
| validate-out | 0.4 → 0.4 | 0.4 → 0.5 (slower) | 0.4 → 0.4 | 7.4-7.6 → 7.3-9.4 | **403-404 → 394-399** |  |
| validate-notin | 0.3-0.4 → 0.3-0.4 | 0.3-0.4 → 0.5-0.6 (slower) | 0.4 → 0.4-0.7 (slower) | 7.3-7.5 → 7.8-10.9 (slower) | 402-405 → 396-403 |  |
| batch-validate | 20.4-25.3 → 15.6-21.3 | **21.3-25.5 → 17.7-19.8** | 18.8-19.0 → 18.8-19.4 | 24.7-24.9 → 24.5-26.4 | **421-423 → 414-419** |  |
| lookup | 0.6-0.8 → 0.7 | 0.6-0.7 → 0.6-0.8 | 0.6-0.7 → 0.7-0.9 (slower) | 7.5-7.7 → 8.9-11.6 (slower) | **401-404 → 393-400** |  |
| uz-decorate | 8.3-8.6 → 8.3-8.4 |  |  |  |  | 8.1-8.2 → 8.0-8.3 |
| uz-text-supp-grp | 0.4-0.5 → 0.4-0.5 |  |  |  |  | **16.0-16.1 → 14.8-15.0** |
| uz-text-both | 23.9-24.6 → 25.3-25.7 (slower) |  |  |  |  | 24.2-25.3 → 24.7-24.9 |
| uz-lookup | 0.7-0.9 → 0.7-0.8 |  |  |  |  | 0.5 → 0.5 |

### ATC 2026 (package CodeSystem)

Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.

| effect | control | inst 1,000 | inst 5,000 | req 1,000 | req 5,000 |
|---|---|---|---|---|---|
| decorate | 0.9-1.1 → 0.9-1.0 | 1.1-1.4 → 1.4-1.5 | 2.8-3.7 → 2.7-2.9 | 10.0-11.0 → 7.6-11.7 | 40.0-44.9 → 40.2-44.5 |
| filter-ext-eq | 1.1 → 1.0-1.1 | 1.0-1.1 → 1.0 | 2.3-3.0 → 2.1-2.6 | 7.8-14.1 → 9.3-12.0 | 42.9-48.5 → 41.4-48.8 |
| filter-ext-in | **0.7-0.8 → 0.6** | 0.9-1.6 → 0.9-1.2 | 2.9-3.6 → 2.8-2.9 | 10.7-13.5 → 7.6-12.7 | **38.5-39.5 → 37.9-38.4** |
| filter-ext-notin | 0.5-0.6 → 0.5 | **3.2-3.3 → 3.0** | 5.4-7.1 → 5.3-6.8 | 11.0-14.0 → 10.1-15.6 | **40.5-40.8 → 39.8-40.1** |
| filter-ext-exists | 0.6-0.8 → 0.6-0.7 | 1.4-2.2 → 1.3-1.7 | **7.1-8.5 → 6.5-6.8** | 8.5-14.2 → 9.1-14.2 | **40.1-41.4 → 39.8-40.0** |
| filter-ext-notexists | 0.5-0.6 → 0.5-0.6 | **2.3 → 2.2** | 5.7-8.0 → 5.1-6.2 | 13.0-17.3 → 11.4-16.7 | **40.4-41.0 → 40.0-40.1** |
| filter-ext-regex | 0.7-0.9 → 0.7-0.8 | 1.5-2.3 → 1.4-1.8 | 3.8-5.4 → 4.2-5.2 | 8.3-14.1 → 9.4-12.9 | 39.3-40.1 → 39.0-39.3 |
| filter-own-eq | **20.7-21.0 → 20.3-20.6** | **1.2-1.3 → 1.2** | 2.3-3.1 → 2.0-2.4 | 10.1-13.9 → 8.5-13.6 | **38.6-38.9 → 37.7-38.5** |
| filter-own-in | 28.0-30.4 → 21.1-35.7 | 1.2-2.0 → 1.1-1.5 | 2.1-3.1 → 2.4-3.1 | 10.0-13.3 → 11.0-14.6 | **38.8-39.2 → 37.9-38.3** |
| filter-own-notin | 21.2-21.5 → 21.1-21.8 | **2.5-2.8 → 2.3-2.4** | 3.5-5.3 → 3.2-4.3 | 10.6-14.6 → 10.5-16.1 | **40.7-41.1 → 39.6-40.1** |
| filter-own-exists | 24.4-31.8 → 21.4-27.5 | 1.7-2.8 → 1.6-2.2 | 3.1-3.8 → 2.2-3.2 | 11.2-14.1 → 9.0-15.5 | **39.7-40.0 → 38.6-39.0** |
| filter-own-regex | 248-250 → 248-251 | **7.3-7.4 → 7.1-7.3** | 7.9-10.3 → 7.5-8.9 | 16.9-19.1 → 16.5-21.1 | **47.4-47.9 → 46.5-47.1** |
| text-supp-grp | 0.4-0.5 → 0.4 | 1.1-1.7 → 1.1-1.4 | **2.2-2.4 → 1.5-1.9** | 11.6-14.5 → 14.0-19.0 | 50.0-50.5 → 48.8-50.2 |
| text-supp-kv | 0.3 → 0.2-0.3 | **0.3 → 0.3** | 0.5-0.6 → 0.4-0.5 | 11.2-13.8 → 11.7-16.1 | **49.0-49.8 → 48.2-48.6** |
| text-both | **1.0-1.1 → 0.8-1.0** | 0.8-1.4 → 0.8-1.1 | 1.7-2.1 → 1.2-1.7 | 11.9-14.6 → 15.2-19.0 (slower) | **49.8-50.7 → 48.9-49.4** |
| text-neither | 0.3 → 0.2-0.3 | 0.2-0.3 → 0.3 | 0.2-0.4 → 0.3 | 10.8-13.7 → 12.1-16.5 | **48.9-49.6 → 48.3-48.6** |
| text-and-filter | 0.5-0.6 → 0.5 | 0.5-0.8 → 0.5-0.6 | 2.0-2.5 → 1.4-2.6 | 12.9-14.2 → 15.0-17.4 (slower) | **49.4-50.7 → 48.9-49.2** |
| validate-in | 0.3 → 0.2-0.3 | 0.3-0.4 → 0.3 | 0.3-0.5 → 0.3-0.5 | 8.6-10.0 → 10.1-12.5 (slower) | **37.4-38.1 → 36.7-36.9** |
| validate-out | 0.3 → 0.2-0.3 | 0.3-0.4 → 0.3 | 0.4-0.5 → 0.3-0.5 | 9.8-10.5 → 8.6-11.4 | **37.2-38.3 → 36.4-37.0** |
| validate-notin | 0.2-0.3 → 0.2-0.3 | 0.2-0.4 → 0.3 | 0.3-0.5 → 0.3-0.4 | 8.5-11.7 → 9.2-9.9 | **37.1-37.9 → 36.3-36.8** |
| batch-validate | **10.3-13.5 → 6.9-10.3** | 12.7-21.2 → 14.4-17.1 | 14.8-19.5 → 11.8-23.5 | 24.3-26.8 → 24.1-28.4 | **48.3-48.7 → 47.0-47.6** |
| lookup | 0.3-0.4 → 0.3 | 0.3-0.4 → 0.3-0.4 | 0.4-0.6 → 0.4-0.5 | 7.1-12.0 → 7.0-8.9 | **37.3-37.6 → 36.4-37.1** |

### Largest memory growth during one request (MiB, peak minus resident before; largest over all passes)

| request | before | after |
|---|---|---|
| sct-req-500000-filter-ext-eq | 3628 | 4139 |
| sct-req-500000-decorate | 3710 | 3736 |
| loinc-req-50000-filter-own-exists | 434 | 2 |
| loinc-req-50000-filter-own-notin | 431 | 4 |
| sct-req-500000-text-supp-grp | 385 | 371 |
| sct-req-50000-decorate | 366 | 378 |
| loinc-none-0-text-supp-grp | 252 | 252 |
| sct-inst-500000-filter-ext-eq | 143 | 154 |
| sct-none-0-text-supp-grp | 116 | 116 |
| sct-req-50000-filter-own-exists | 101 | 7 |
| sct-inst-1000-filter-own-exists | 97 | 14 |
| sct-inst-500000-filter-ext-exists | 85 | 0 |

## Memory and start-up of installed supplements

Resident memory after start, branch binary, three starts each (`startrss.sh`):

| installed | resident | ready after |
|---|---|---|
| editions, ATC, Uzbek pack (no synthetic supplement) | 117 MiB | 0.42 s |
| + the synthetic 1k, 5k and 50k supplements | 455-456 MiB | 1.26-1.27 s |
| + the 500k SNOMED CT supplement (on disk, index already built) | 1,930-1,931 MiB | 5.20-5.24 s |

An installed supplement of 1,024 concepts or more is indexed into a `v6` SQLite file (188 MB for
the 500k one), but `Indexed::installed` keeps its concept array in memory as well, to build the
text index at start; so the "on-disk" 500k supplement costs about 1.5 GiB and 4 s of start-up.
Not changed in this task (a read of the supplement resource and the text index both use the
in-memory concepts); it is the strongest argument in the overlay proposal.

## Comparison with the JS engine

`benchmarks/supplements/js_compare.py` sent the 338 requests without the 500k supplements to the
JS engine (`engine-pr-fixes/cut-spike`, `redesign/405`, read-only), configured by
`tools/js_oracle.py` from the same manifest (same edition files, same installed supplements), and
compared status, codes in order, total, `used-supplement`, `valueset-unclosed`, validation
results and the looked-up property: **207 of 338 agree**. Differences, by kind (reported, not
fixed; run `task87/runs/js`):

- **Uzbek pack applied by JS without being asked.** It is `codesystem-supplement-type = lang-pack`
  without `codesystem-supplement-global`; JS applies every lang-pack, this server only global
  ones (manifest `global_supplements` or the global extension; the replay manifest lists it as
  global). This is behind the `uz-*` control differences and part of the LOINC `decorate` ones.
- **SNOMED CT whole system with a supplement-only filter** (`x-review =`, `in`, `exists`, `regex`):
  JS lists inactive concepts too (total 250 for the 1k supplement's draft codes, in another order);
  this server lists active concepts only (179), in supplement order.
- **SNOMED CT negative filters** (`not-in`, `exists false`, and the edition-owned `not-in` /
  `exists`): the pages differ in order (first codes JS `100005`, `101009`; this server `254291000`, `251893009`); whether the selections differ was not checked.
- **LOINC and ATC `not-in` / `exists false` on a supplement-only property:** JS 422
  `FILTER_NOT_UNDERSTOOD`; this server answers.
- **`regex` on an edition-owned property** (`definitionStatusId regex 900.*`): JS selects nothing
  (total 0); this server adds the supplement's matching values (72 codes). Why JS gives none was not
  investigated.
- **SNOMED CT text through supplement designations** (`grp07`, `kv042`, nl): JS finds none; this
  server finds the supplement's concepts. LOINC and ATC agree.
- **`$batch-validate-code` with `useSupplement` at the top level:** JS answers every entry
  `FILTER_NOT_UNDERSTOOD` (the supplement is not applied to the entries); this server validates.
- **`$lookup` with `property=x-review`:** JS returns the supplement's display but not the
  requested supplement property.
- **`used-supplement` on a decorated page** with no supplement concept on it: JS reports the
  applied supplement; this server reports it only when one of its concepts contributes.
- ATC filters on `dddUnit` differ in total between the two servers with or without a supplement
  (controls included), so they are a base difference.

Task 94 matched most of these to the JS server (207 -> 297 of 338); what changed and what is
left is in [RESULTS-94.md](RESULTS-94.md).

## Left unchanged that looks wrong or worth a decision

- A request body over `max_request_bytes` (default 32 MiB) is refused with 413 `too-costly`
  after the server has read 36 MB (curl sees the 413); a client that writes the whole body
  before reading (Python `http.client`, the first smoke run here) sees a broken pipe instead.
  The workload manifest raises the limit to 256 MiB.
- A 500k-concept request-supplied supplement: 4.5-6.3 s and up to 3.6-4.2 GiB of growth per
  request (glibc; memory is kept by the allocator afterwards, the process ends the run at
  11.1-11.2 GiB resident), never kept by the upload index (over its 64 MiB budget).
- On-disk installed supplements hold their concepts in memory too (above).
- The ordering of text pages with supplement-only hits (edition rank, then supplement order) and
  the SNOMED CT active-only rule for supplement-only filters differ from JS (above).

## Not verified

- Workloads with several supplement filters in one value set, several includes combined
  (`page_union` falls back to complete selections when a supplement filter is present), RxNorm,
  NDC and ICD-11 editions, CPT (still the general path), and concurrent clients.
- The memory growth figure for the 500k request-supplied supplement is dominated by allocator
  reuse: from pass to pass it is 100-4,200 MiB on both sides.
- First-use numbers depend on workload order (a first touch of a large supplement pays its
  resolution once per edition file).
