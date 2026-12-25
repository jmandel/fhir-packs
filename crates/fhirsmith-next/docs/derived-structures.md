# Structures the server derives from an edition and keeps outside the file (task 164)

The input to the edition-format decision: every structure the Rust server still builds from a
`tx-terminology/1` edition file and keeps in memory (or on disk) outside it, after task 164.
It updates the 22 rows of the task 164 audit
(`../.agent-scratch/fhirsmith-next/task164/rust-derived.md`, main `380602c`).

**Measured** costs are from `src/edition/derived_probe.rs` (an ignored test; one build on a
fresh reader after a warm-up build, page cache warm; sizes computed from what the built
structure holds, not RSS), run on SNOMED CT International 20260701, LOINC 2.83, RxNorm 03022026
and NDC 20261117 (`task164/logs/derived-probe.txt`), or from the benchmark runs named in the row.
**Read** costs are quoted from the document named. "n/a" means the edition has no such
structure (the server does not build it there).

Category, one of:

- **removed in 164**: the file already holds it; the server now reads the file.
- **file holds it**: the server keeps a decoded copy of a stored row or array (as the JS reader
  does); nothing to add to the format.
- **format candidate**: a pure function of one file; the table or key that would replace it is named.
- **stays**: depends on two files, on the request or on a supplied resource.

| # | Structure (code) | What it is for | Cost: SNOMED CT Intl / LOINC 2.83 / RxNorm (time to build, memory) | Category |
|---|---|---|---|---|
| 1 | Edition sidecar `.fssc` (was `edition/sidecar.rs`, opt-in) | Code -> id, concept rows, statuses, text-search names, mapped instead of read through SQLite | Was (AGENDA row 162): 2.0 s, 148.5 MiB / 3.2 s, 285.5 MiB / 0.9 s, 68.8 MiB on disk | **Removed in 166**: page rows are read from the `concept` table by id; measured cost of the removal in docs/history/format-prototypes.md |
| 2 | RxNorm name postings `rxnorm_names` (`edition/search.rs`, start thread) | Text filter on an RxNorm include that lists codes (word -> concepts over every concept's display and English atoms, archived concepts included, with stems) | Measured: n/a / n/a / 1,178 ms, 18.05 MiB (`held_bytes`) | Format candidate: `ix_word` rows for RxNorm over the same names (the audit read in the JS builder that RxNorm `ix_word` covers only concepts with SUPPRESS and only `item.text`, not `concept.display`: text-index.js:85-90); whether `ix_word`'s word and stem rules (`text-match/1`) equal this server's was not checked |
| 3 | RxNorm code rank (`Edition::rxnorm_code_rank`) | Order of RxNorm pages listed FHIRsmith's way (code byte order) | Measured, before: 115.6 ms (sort of 336,430 codes) and 1.28 MiB; now the decode of #6, 0.4 ms | **Removed in 164**: the file's `ix_order` rank is that order; equal for 336,430 of 336,430 concepts (`task164/scripts/verify_rank.py`, the only installed RxNorm edition and its fixture) |
| 4 | Edition name languages `Source.text_languages` | Which requested language a text search or display uses for a native edition | Measured, before (start-thread scan): 175 ms / 305 ms / 51 ms (NDC 124 ms); now meta `languages`, read at open | **Removed in 164**: meta `languages` gives the same primary subtags on all 31 installed editions and 13 fixtures (`task164/logs/langs.txt`); `SELECT DISTINCT lang FROM ix_word` does not (ICD-11 x3 and NDC have no `ix_word` rows; LOINC 2.81 and 2.82 lack el, et, it, pl, ru, tr, zh). The two definitions differ in principle: meta counts inactive items and definitions without a use, the scan did not (SNOMED CT active only); no installed file shows the difference |
| 5 | LOINC search names by language `language_names` (`search_names_in`), English on a start thread, others on first use | LOINC text filter: which items a search scores in that language (not RELATEDNAMES2) | Measured: n/a / en 360 ms, 2.72 MiB (356,070 names); de 321 ms, 0.26 MiB (34,153) / n/a | Format candidate: `search_name_page` (proposal), or a WITHOUT ROWID table `(lang, concept_id, item_id)` of the searchable names |
| 6 | Decoded stored rank `Source.rank` | Sorted pages: SNOMED CT is-a with FHIRsmith order, `expansionOrder: stored`, LOINC answer order and text ties, RxNorm code order (#3) | Measured: 1.4 ms, 2.04 MiB / 0.3 ms, 0.98 MiB / 0.4 ms, 1.28 MiB (NDC 1.4 ms, 4.00 MiB) | File holds it: `ix_order` rank, decoded once (JS keeps the same arrays, orders.js) |
| 7 | SNOMED CT search default `Source.search_default` | Text-search language when the request names none the edition has | Not measured: one string from `code_system.default_language` and #4 | File holds it |
| 8 | Alias owners `alias_owners` (`edition/alias_codes.rs`) | Expansions listing aliases (NDC 11-digit codes, ICD-11 short codes) | Measured: n/a / n/a / n/a (no resolving identifiers); NDC 474 ms, 2.63 MiB (689,093 owners) | Format candidate: the owners as a stored list (an `ix_order` name, ascending concept ids of the resolving identifiers that are not codes) |
| 9 | Whole-edition walk `whole_walk` | Whole SNOMED CT / LOINC includes walked FHIRsmith's way (`fhirsmith_expansion_order`), whole-edition excludes | Measured: 68 ms, 1.46 MiB (383,345 concepts) / 24 ms, 0.98 MiB (257,266) / n/a | Format candidate: one more `ix_order` name (the walk with children in concept-id order; `walk` is cs-snomed's release order) |
| 10 | SNOMED CT non-ASCII folded names `folded_names` | SNOMED CT text search when no `ix_word` candidate list is available | Measured: 220 ms, 0.19 MiB (1,323 names) / n/a / n/a | Format candidate: the folded words in `ix_word` (not checked whether `text-match/1` already folds them) or a small table `(item_id, folded text)` |
| 11 | Map targets `map_targets` (`edition/maps.rs`) | Reverse `$translate` through the implicit maps (LOINC `LOINC_MAPS`, ICD-11 Foundation) | Measured: n/a (no mapping rows) / 8.0 ms, 2.10 MiB (14,077 targets) / n/a | Format candidate: an index `mapping(system, code)` (the table's key is `(concept_id, system, code)`) |
| 12 | Identifier-scheme modules `identifier_modules` | Implicit `?fhir_cm=<module>` ConceptMaps of SNOMED CT modules with LOINC identifiers | Measured: 0.0 ms, none (Intl has no identifier schemes) / n/a / n/a; SNOMED CT LOINC Extension 20261021: 41 ms, one module with one scheme (a few bytes) | Format candidate: a meta key (module -> schemes) |
| 13 | RxNorm live concepts `live` (per reader) | RxNorm expansions and validation that leave out archive-only concepts | Measured: n/a / n/a / 0.1 ms, 0.03 MiB | File holds it: the SUPPRESS `ix_set` kind-6 row, decoded |
| 14 | RxNorm searchable concepts `searchable` (per reader) | RxNorm whole-system text search (live, TTY other than SY) | Measured: n/a / n/a / 0.5 ms warm (15 ms on a cold page cache), 0.03 MiB | Format candidate: one stored set (`ix_set` row); JS computes the same (`_rxSearchable`) |
| 15 | Display texts `DisplayTexts` (per reader pool, LRU, 256 MiB) | SNOMED CT `display regex` with no literal to narrow by | Read (AGENDA row 127): Intl English 1.4M texts, +72 MB, 438 ms / n/a / n/a | Format candidate: FSN and synonym texts packed per language (a `search_name_page` that also kept them) |
| 16 | Edition-to-edition id maps `Readers.id_maps` (LRU 64 MiB) | Include one edition, exclude another of the same system | Read (readers.rs:39, AGENDA row 127): about 2 MiB a SNOMED CT pair, 195 ms once per pair | Stays: a function of two files |
| 17 | Shared native filter sets `filter_sets` (reuse layer) | A repeated filter on the same edition | Per request shape | Stays: depends on the request |
| 18 | Listed ordinals `listed_ordinals` (reuse layer) | A value set's listed codes the edition has and lacks, for its expansion and for the messages of a failed validation | Measured (`task164/results/listed1.ndjson`): with the layer off, repeated requests take up to 1.53x (`listed-1000-absent` 4.35 against 2.85 ms, `cmp-one-include-5000-codes` 11.05 against 7.43) | Stays: depends on the request. A single `$validate-code` of a listed code never uses it (below) |
| 19 | Resource codes as edition ids `Indexed.edition_ids` | Supplements and resources laid over a native edition | Per resource | Stays: depends on the resource |
| 20 | Open-time reads kept on the reader (`T1`, `Config`, catalog), with two scans (`SELECT DISTINCT system,property_id FROM mapping`, identifier `resolves` kinds) | Every request | Measured open: 0.9 ms / 2.1 ms / 0.6 ms (NDC 19.6 ms, its identifier probe) | File holds it, except the two scans: format candidate, two meta keys (the map systems and properties; which alias kinds the file has) |
| 21 | Edition file digests (`digest_cache.rs`) | Manifest digest checks at start | Not measured | Stays: a file cannot hold its own digest |
| 22 | Code constants that duplicate file data | `LOINC_CLASSTYPES` (CLASSTYPE names) | n/a | **Removed in 164**: read from `value_label` (equal on LOINC 2.81, 2.82, 2.83). `IDENTIFIER_SCHEMES` and `LOINC_MAPS` stay code; FORMAT-COMPAT.md:49 says the file has no home for them (format candidate: meta keys) |

## What task 164 changed

Commits on `task164-file-first` (no answer changed; every body equal to main's on the requests
below):

1. RxNorm code order is the stored `ix_order` rank (#3); the start thread no longer sorts 336,430
   codes (115.6 ms).
2. LOINC CLASSTYPE names come from `value_label` (#22).
3. Edition name languages are meta `languages` (#4); the start-thread scan (0.05-0.31 s an
   edition, measured above) is gone. A CPT database has none (its scan failed at start: no
   `item` table).
4. `$lookup` reads a repeated `property` once, as `tx/params.js` does.
5. A reverse `$translate` reads its hits' concepts in one statement (at most 13 hits a code in
   the installed files, so no measurable time).

Not changed, with the reason:

- **Inline value set, single `$validate-code`**: already as JS does. `ConceptList::lists` scans
  the listed concepts for the code (the first four codes asked), and only the matched code is
  read from the edition: `vcvs/listed-10000-present` reads 2 statements, 6 SQLite rows (trace).
  `listed_ordinals` is used only for an expansion and for the messages of a failed validation
  (`Node::invalid_messages`, which JS also builds from every listed code). With the layer off a
  validation whose code is listed takes the same time (`listed-10000-present` 5.18 against 5.22
  ms), the failed ones up to 1.53x longer, so the layer stays. The `tr-inline-*` requests of
  docs/bench/remaining-slow.md that it names are ConceptMap `$translate` calls with an inline
  ConceptMap of example.org codes, not value set validation.
- **Designations 2,000 rows a statement** (JS `designationRows`): tried, no gain.
  `lnc-desig-langs-c1000` 53.6 ms with 2,000 codes a statement against 53.6 ms with 256 (two
  runs, servers swapped; the other eight designation pages within 1 ms either way). Left at 256.
- **`$closure` reads per added concept**: left. A `$closure` call adds a few concepts, no
  benchmark request exercises it, and the ancestor walk of a hierarchy without a stored closure
  is a recursive statement per concept that does not batch simply.

## Measurement notes

- Probe output: `task164/logs/derived-probe.txt` (the four editions above and SNOMED CT LOINC
  Extension 20261021). Times are one build each; the RxNorm searchable set took 14.8 ms on the
  first run (page cache cold for its `ix_set` rows) and 0.5 ms on the second.
- Start of the replay manifest (run `task164/runs/ab1`, both servers started together): main's
  lowest-priority start thread spent 7.53 s on the name-language scans of the 30 editions; on the
  branch there is no such step. RxNorm name postings (#2) are ready in 1.73 s against 1.87 s.
- Requests, answer reuse off, per-call minimum of 5 rounds (`task164/results/ab1.ndjson`: task
  149's `lsub`, `patho`, `vcvs` and `search` areas and 31 of task 148's requests: RxNorm pages
  and searches, LOINC CLASSTYPE filters, designation pages; 250 requests), main `380602c`
  against the branch, sidecar off on both. All 250 bodies are equal but the two metadata ones
  (they name the listening port). Changes beyond noise: `$lookup` with `property` repeated
  100,000 times (`patho/rep-property-100000`) takes 100.5 ms, was 106.6 (a second run: 102.6,
  was 114.6; cold JS 81.8, task 163 77.2). Three requests that were 1.10-1.14x slower in that
  run were not in a second run with the servers on each other's CPUs, and one of them
  (`lk-rxn-star`) was faster on the branch in 25 rounds each (5.31 against 7.21 ms).
- New request shapes, with cold JS (`task164/results/ab2.ndjson`, bodies equal to JS's): reverse
  `$translate` SNOMED CT 87612001 to LOINC (13 hits) 0.35 ms, was 0.36, cold JS 2.35; one hit
  0.31, was 0.35, JS 1.94; `$lookup` of a LOINC code's CLASSTYPE 0.47, was 0.52, JS 0.93;
  `CLASSTYPE = "Laboratory class"`, count 10, 0.95, was 1.02, JS 4.4.
