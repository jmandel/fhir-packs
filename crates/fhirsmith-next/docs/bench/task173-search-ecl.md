# Text search, ECL refinement and heavy expansions (task 173)

Branch `task173-search-ecl` on main `baadd68`. Measured 2026-11-30 on the 6-core development box, loopback only.
No answer changes, no new table, file or sidecar, nothing kept between requests.

## Method

- **Per-call timing**: `task163/scripts/trio.sh` (copied to `task173/scripts/trio.sh`, which also sets
  `FHIRSMITH_ANSWER_REUSE=off`) with `RS0` = main (`baadd68`, sha256 `5e3ebf73…`, the binary of task 171) and `RS1` =
  this branch, both sidecar off, no JS; `bench148.py` / `bench.py` as task 163 used them. Numbers are per-call minimums
  in ms (5 rounds, 3 for calls over 1 s). The cold JS column is task 163's run `a2` (FHIRsmith `5ae37b26`, cache off).
- **Bodies**: round-1 bodies of main and the branch compared with `bodycmp.py` / `bench.py`'s `agree_rs01` for every
  request timed: all 413 of task 148 and all 406 of task 149 (run `full2`, the final binary), the 13 extra text
  searches of `task173/extra-text.json` (ICD-11, NDC, LOINC and SNOMED CT in other languages), the 11 RxNorm
  searches of `task173/rx.json`, and the 116 EX04 requests (masked SHA-256 per request).
- **Profiles**: a frame-pointer build of each binary (`RUSTFLAGS=-C force-frame-pointers=yes`), `perf record -g`
  on the server while a request is repeated (`task173/scripts/bench148fp.py`), call paths summarised by
  `task173/scripts/under.py`.
- **EX04**: `task173/scripts/ex04.sh` starts the server in task 171's 4-CPU / 16-GiB scope on the Health Samurai
  data (`task171/scripts/up.sh`, `DATA=hs`), times each of the 116 pool entries serially (5 rounds, minimum), then runs
  the benchmark's own `k6/EX/EX04.js` at 50 users for 20 s. Answer reuse off unless stated ("reuse on" is the
  server's default, as deployed and as task 171 measured).
- Gate: `cargo test --release --locked --all-targets -- --include-ignored` with `FHIRSMITH_EDITION_DIR` set to
  `editions-t1/fixtures`: 643 passed, 0 failed (lib 253, 5 new); `cargo clippy --release --all-targets -- -D warnings`
  and `cargo fmt --check` clean.

## Changes

Per-call minimum ms, main -> this branch (run `full2` unless noted), cold JS from task 163's `a2`. Bodies equal
for every request listed.

| commit | change | requests (ms: main -> branch; cold JS) |
|---|---|---|
| `0f45e8e` | `text_search::words`: a non-ASCII name that is already NFD and NFC and has no mark (most have only a dash or a quotation mark) is split as it is, without the NFD / fold / NFC pass (test: 14 strings with marks, jamo, singletons, Hangul, CJK against the old pass) | `icd11-mms-text-a` 462 -> 370 by itself (run `ab-v3`; with `3df2085` 268, below) |
| `929070f` | cached statements for the normal-form and label reads that ran `query_row` (a prepare per call) once per concept, the classifier's two, and the default language | `sct-props-many-c1000` (11 properties incl. `normalForm`) 272 -> 244; JS 318 |
| `1c33b59` | ECL refinement relations streamed: the statements are driven by the keys in order (`rarray` outermost), so rows arrive grouped by concept and are merged into one reused buffer, 4,096 keys a statement, instead of a `HashMap<Id, Vec<Relation>>` per 512 keys; a group's groups and counted pairs sorted, not hashed | `< 404684003 : { 363698007 = *, 116676008 = * }` 109 -> 91 (JS answers 500 in 11); the same under 64572001 105 -> 92; `< 404684003 : [2..*] 363698007 = *` 87 -> 72 (JS 249); `< 105590001 : R 127489000 = *` 10.5 -> 9.1 |
| `0967704` | text search: postings decoded as `IdSet`s, intersected word at a time, united pairwise (no `HashSet` of members); page texts read in id order into one buffer (CROSS JOIN, or one walk of the id span when the ids are more than a sixth of it), one shared ICU collator; SNOMED CT code prefixes tested as `id<=active` on the code index instead of reading each row for `active=1`; candidate names read with the ids outermost | `mx-sct-text-a-o8000` 8.9 -> 5.0; `sct-find-text-o10000` 5.7 -> 3.1 (JS 74); `sct-text-finding-a-c1000` 7.0 -> 4.3 (JS 84); `vs-condition-code-text` 11.9 -> 8.5 (JS 61); `vs-body-site` 4.8 -> 3.1; `rx-text-scd-mg` 100 -> 88 (JS 2,125); `rx-text-tablet` 79 -> 68 (JS 658); `rx-text-digit` 79 -> 68; `lnc-text-a` 25.0 -> 21.9 (JS 191); `mx-lnc-text-a-o50000` 43 -> 35 (JS 273) |
| `0a2b342` | listed-code text filters: when the query's word postings name fewer concepts than the list, the candidates' codes are read by id and kept when listed, plus the listed codes the text begins; RxNorm through its name postings (`NamePostings::candidate_bound`), other systems with `ix_word` (LOINC) through `word_candidates`, the search then running within those listed concepts. SNOMED CT keeps its path. Tests: both paths answer alike on the RxNorm and LOINC fixtures (3 list densities, 10 queries) | EX04, below: RxNorm 33,341-code value set with a filter 71.5 -> 46.2 a call, LOINC 18,566 40.1 -> 26.5 |
| `476c220` | ECL dotted attributes (`expr . attribute`) of named plain refinable link attributes: the values whose stored `attribute = value` posting holds a source, read while that costs less than the sources' links (one posting row or fifty members against one seek per source and attribute), else the links as before. Test: postings and links give the same targets for seven sources | `<< 404684003 . 363698007` 79.5 -> 2.3 (JS 269); with count 0 80.3 -> 2.2 |
| `a025fee`, `bba7ee7` | `filter_contains`: the filter tested last (when tested twice in a row) and its members kept for the request and compared as a value, instead of writing the filter as JSON text for every concept tested; the bitmaps shared (`Arc`) | `imp-dis-and-isa-22298006` (is-a 22298006 over an imported value set: each imported code tested against one filter) 580 -> 476 (JS 1,532) |
| `3df2085` | text search that scans names (no word index, as the ICD-11 and NDC files, or a needle under three characters): the language tested in SQL by its prefix first (a superset; the exact test stays), so other languages' names are not lowercased and searched | `icd11-mms-text-a` 458 -> 268 (JS 580); ICD-11 `de` 415 -> 232, `ab` (count 100) 406 -> 225, `a` in French 747 -> 638, in Spanish 798 -> 701 (run `ab-v11`) |
| `a4842f3` | a page ordered by code (not LOINC) takes the codes the code search read of its concepts (the concept table's own, not aliases) instead of reading the tied concepts again | `sct-text-root-digit` (SNOMED CT `1`, 95,000 codes tied at 100) 155 -> 37 (JS 192) |

All 819: 413 of task 148 summed 11,971 -> 11,196 ms, 29 faster by more than 10% and 1 ms, none slower by that
much; 406 of task 149 summed 13,591 -> 13,648 ms, 3 faster, 4 slower by that much in this run. Re-run with 12
rounds (run `recheck149`) three of the four are within noise of main (`batch/cs-same-1000` 20.0 -> 22.2,
`patho/long-code-1000000` 6.8 -> 7.0, `upload/cs500000-vc-first` 662 -> 705, an upload this branch does not touch);
`patho/ws-inner-20m` (a 20 MB body of whitespace) stays 26 -> 33. Its profile is the same function on both binaries
(serde_json's `has_next_key` whitespace loop, 55% vs 65%, no new work); the step appears between two builds that
differ only in a text-search SQL string (`v8` 26, `v11` 33), and the function's address modulo 64 is 16 (main) and
0 (`v8`) on the fast binaries and 48 (`v11`) and 32 (branch) on the slow ones: code placement, not work, and it will
move with any rebuild.

## The starting points of the brief

1. **`rank_scores` read every hit.** Not quite: `page_of_scores` already kept only the scores inside the page's score
   interval, so `rank_scores` read the text of the page's tie buckets and what lies between them. The reads were still
   slow where a bucket is large: a `String` per row through `id IN rarray` (SQLite first copies the ids into a temporary
   index), and a new ICU collator per call. Now the ids are read in id order with `rarray` outermost (or, when the
   ids are more than a sixth of their id span, one walk of the span), into one buffer, with one shared collator; and
   a code search's own reads of the codes are reused for a page ordered by code (commit `a4842f3`). Order is exactly
   as before (test `search_pages_equal_a_full_sort`: six offsets, 14 queries on the LOINC, SNOMED CT and RxNorm
   fixtures, against a full sort written as the old code read).
   **How often real searches have huge tie buckets**: measured over the Health Samurai pools (the 1,702
   `multi-system-text` entries on each of their systems and the 141 SNOMED CT `filter-terms`, 4,061 searches on
   SNOMED CT 20260701, LOINC 2.82, RxNorm 03022026, at the pools' counts): the page read more than 1,000 texts in 10
   searches and never more than 10,000; over all 4,061 it read 307,000 texts for 1.7 million hits. The large
   buckets come from code-like text (a digit: `1` ties 95,000 SNOMED CT codes at score 100), which is what the
   code reuse addresses (`task173/tie_stats.rs`, the measurement, not on the branch).
2. **`word_candidates` HashSet.** Postings now decode to `IdSet`s, are intersected with the earlier tokens' concepts
   (word at a time where both are dense) and united pairwise (a prefix can read thousands of small postings), with
   the probe path for large postings kept. Rarest-first ordering was not done: the stems a token adopts from the
   index are taken in query order up to the first token at which nothing remains, and the listed SNOMED CT path
   depends on that order (`listed_displays_use_imported_stems_only_as_far_as_the_edition_search_reaches`); with the
   sets, a multi-token search over real queries was not where the time went.
3. **`relations_sql_of`**: streamed (commit `1c33b59`). What remains of the grouped wildcard refinement is SQLite
   reading 160,000 link rows for 64,000 candidates: the same statement in the sqlite3 shell takes 56 ms; a range
   scan per concept with the attributes tested after (`+property_id`) takes 79 ms; the request is 95 ms.
4. **Designation-heavy pages** (`lnc-desig-langs-c1000`): profiled, not changed. SQLite is 12% of the request; the
   rest is building and filtering `serde_json::Value` designations (all languages are built, the ten asked for are
   kept later in `indexed::designation_matches`). Reading only the asked languages would cross the facts / engine
   boundary that task 174 is replacing.
5. **EX04** (below).
6. **The slowest of the 413**: the shapes that are general and in this task's files are the rows above; the rest
   are listed under "Left".

## EX04: where the time goes

Health Samurai EX04: `$expand` by URL of ten large VSAC extensional value sets (2,278-33,341 listed codes),
counts 10/100/1,000, and 86 of the 116 entries with a text filter (`aspirin`, `glucose`, `staphylococcus`, ...).

**Profile of main** (frame-pointer build, 50 users in 4 CPUs, answer reuse off; `task173/runs/ex04-base-fp`): of the
server's CPU, 39% `listed_text_hits` (14% reading every listed code by code to find its concept, 10% reading the
listed SNOMED CT concepts' displays and names, 3% testing them), 34% `listed_ordinals` -> `Edition::absent_codes` (a
statement that looks each listed code up: the listed-ordinals reuse layer keeps this between requests when on), 13%
`indexed::name_matches` (the annotation matcher over the value set's own listed displays), the page itself about 1%.
**The claim that parsed definitions churn through the 16 MiB `DEFINITIONS` cap and are re-parsed into `Value` trees
did not show**: JSON parsing of definitions is not in the profile (under 0.5% in all). Listed codes are re-resolved
per request, as claimed: twice with reuse off (ordinals, then the text filter), once with reuse on (the text filter).

**After** (`0a2b342`): a filtered RxNorm or LOINC request reads only the query's candidates (a few hundred to a few
thousand) instead of the whole list. Per call, mean of the entries' minimums (main -> branch, reuse off; reuse on):

| value set | entries | reuse off | reuse on (default) |
|---|---|---|---|
| RxNorm, 33,341 codes, filtered | 10 | 71.5 -> 46.2 | 49.3 -> 23.6 |
| LOINC, 18,566 codes, filtered | 10 | 40.1 -> 26.5 | 29.2 -> 14.6 |
| RxNorm, 4,613 codes, filtered | 8 | 9.0 -> 5.5 | 6.3 -> 2.7 |
| RxNorm, 2,394 codes, filtered | 8 | 6.1 -> 3.9 | 3.8 -> 2.5 |
| SNOMED CT, 9,497 codes, filtered | 8 | 26.0 -> 26.2 | 19.7 -> 18.9 |
| SNOMED CT, 6,143 / 6,785 codes, filtered | 18 | 19.4 -> 19.0 | 15.1 -> 14.5 |
| the 30 unfiltered entries | 30 | unchanged | unchanged |

All 116: summed per-call minimums 2,268 -> 1,800 ms (reuse off), 1,513 -> 1,049 (reuse on); bodies equal for all
116 in both modes. The benchmark's own script at 50 users in 4 CPUs / 16 GiB: **262 -> 416 requests/s** with reuse
on (p50 188 -> 119 ms, p95 246 -> 145), 198 -> 242 with reuse off (p50 250 -> 204). (Task 171 measured 294/s on main
with the whole default data set; this run starts the same server with the same data each time, in this session.)

Left in EX04: SNOMED CT filtered requests (34% of the serial sum) read every listed concept's display and test it,
and a display that matches is a hit whether or not the word postings name the concept: the postings index
designations, and whether they cover every listed concept's display (an inactive concept's, say) was not checked, so
the few-candidates path is not taken for SNOMED CT; `absent_codes` with reuse off (0.4 us a code, the floor of an
index seek per code in SQLite: 33,341 codes take 13-14 ms in the sqlite3 shell whichever statement shape); and
`indexed::name_matches` over the value set's listed displays (engine code, not this task's).

## Tried and dropped

- **Keeping more of a request's code -> id map** (`typed.rs` `remember`, `KEPT_ROWS`, 16,384): a 100,000-row page
  (`tc-find-threshold-100k-c100k`) finds its codes' ids again by a scan of the whole concept table (30% of its time)
  because the map holds 16,384. Raising the bound to 131,072 made that request 251 -> 118 ms and
  `imp-dis-and-isa-22298006` 469 -> 357, but import-heavy requests 8-14% slower (`imp-wide-union-200` 516 -> 564,
  `imp-wide-intersect-200` 391 -> 443, `xi-import-64572001` 117 -> 127: they read many codes and look few up).
  Keeping the ids only and reading their codes when a lookup needs them was worse (+23% on the imports: they do look
  up). A faster hasher for the map did not change it. Dropped; the fix belongs where the page's ids are known
  (the engine passes codes to the display read).
- **RxNorm: drop the concepts a whole-system search cannot find before reading names** (instead of after): under 5%
  on six RxNorm searches (most candidates are searchable). Reverted.
- **`code IN rarray(?)` -> `rarray` outermost for code lists**: 17% on the statement in the sqlite3 shell (33,341
  codes, 35 -> 29 ms), about 1 ms on an EX04 SNOMED CT request. Not done (many call sites, some depend on the
  `IN` form's de-duplication and order).
- **Rarest-first token order** and **ICU sort keys** for large LOINC pages: not done. The first changes which index
  stems a query adopts when a token empties the candidates (see above); the second costs more than it saves (a full
  sort of 60,000 LOINC displays spends 10 ms in `compare`, about 10 ns a call; ICU documents key generation as
  costlier than comparison).
- **SNOMED CT listed text filters by candidates**: not done (display coverage not established, above).

## Left, for other tasks (measured, not changed: outside this task's files)

Profiles of the slowest of the 413 after this branch (frame-pointer builds, `task173/runs/perf-v5`):

- `tc-props-find-c10000` (1,150 ms), `tc-lnc-desig-c10000` (283), `tc-desig-find-c10000` (156),
  `lnc-props-c1000` (185), `lnc-desig-langs-c1000` (55, JS 39): SQLite 12-16% of each; the rest is building,
  filtering and writing `serde_json::Value` facts (task 174).
- `icd11-mms-c10000` (1,032 ms): 69% `read_facts_with` reading every row's full facts (links, literals,
  designations and, per concept, `postcoordination_axes`, 17%) for a page that lists no property. The choice of
  full facts for rows that may nest is in `catalog.rs` `expansion_bulk` / `rows_never_nest` (task 163 made RxNorm
  rows flat the same way); ICD-11 rows need only their parent.
- `sct-props-many-c1000` (244 ms): 30% `catalog::lookup_kept` -> `raw_lookup`, one full single-code fact read per
  concept for `normalForm` / `normalFormTerse`.
- `imp-wide-union-200` (517), `imp-wide-intersect-200` (390), `imp-diamond-14` (306), `imp-chain-big-4`,
  `xi-*`: the engine's `clause_keys_unlocated` / `keys` (a `Key` per code into a set, hashing and dropping them);
  `imp-dis-and-isa-22298006` after this branch: `resolve -> plain_id` per imported code (17%) and the catalog's
  per-code `split_filters`, `version`, `edition`, `source` (28%).
- `tc-find-threshold-100k-c100k` (256): the page's 100,000 codes found again by code (above).
- Grouped refinement (`sct-ecl-refine-two`, 91 ms): SQLite reading 160,000 link rows (56 ms in the shell).
