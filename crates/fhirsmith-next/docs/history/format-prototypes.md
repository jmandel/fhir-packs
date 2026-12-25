# Edition format prototypes (task 165)

> Status (AGENDA row 170): none of this is in the code. Josh judged every addition too small a gain for its complexity, so the edition format stays `tx-terminology/1` exactly as the builder writes it, and the converter, the readers and the sidecar are deleted (tasks 166, 168, 169, 170). The gains given up are one-time first-request costs: first reverse `$translate` 10-18 ms instead of 0.9 ms, first NDC 11-digit page 600 ms instead of 72 ms, first long whole-system walk about 70 ms instead of 2.5 ms; and 1-4 ms on 1,000-10,000-row pages. This file is kept as the record of what was measured; the files and commands it names no longer exist.

The question: with the opt-in sidecar off and the derived structures that docs/derived-structures.md marks
"format candidate" read from the edition file instead of built at start or on first use, how fast is the
server, and which additions to the shared `tx-terminology/1` format are worth proposing?

Scope after two changes from the coordinator during the task: (1) the renumbered variant (B) was dropped
(below, one paragraph); (2) inside the additive variant (A) a structure is kept only if it makes some
request shapes faster and no measured shape slower than about 1.05x, each structure judged on its own;
(3) SQLite's own features were to be evaluated next to custom encodings, preferring the native feature
when it is within about 10%.

Everything was done on copies (`../.agent-scratch/fhirsmith-next/task165/copies/additive/`) of SNOMED CT
International 20260701, LOINC 2.83, RxNorm 03022026 and NDC 20261117; no installed edition, importer, the
format spec or any JS checkout was changed. Scripts, runs and logs: `../.agent-scratch/fhirsmith-next/task165`
(`scripts/`, `runs/`, `results/`, `logs/`).

**Code** (branch `task165-format-proto`):

- `src/edition/format_proto.rs`: the converter (`convert`, each structure computed by this server's own
  code from the file, so a reader of the stored structure answers as one that derives it), the reader's
  view of which structures a file has (`Present`, from meta keys), the page and name codecs, tests.
- `examples/format_proto.rs`: `cargo run --release --example format_proto -- COPY.db [--only a,b]
  [--page-size N]`; `--check-encoder FILE.db` re-encodes the file's Roaring blobs (below).
- `examples/format_probe.rs`: SQL-level read costs on a converted copy (concept rows three ways).
- Reader: `typed.rs` `codes`, `typed_bulk.rs` (`rank_rows`, `read_expansion_displays`,
  `flat_expansion_rows`), `search.rs` (`stored_names`, `name_word_candidates`, `search_scores`,
  `listed_snomed_text_hits`), `filters.rs` (`display_regex`, opt-in), `edition.rs` (`usual_whole_ids`,
  `rx_searchable`), `alias_codes.rs`, `maps.rs`, `format1.rs` (open-time keys), `catalog/load.rs` (start
  threads skip what the file holds). Every path falls back to today's code when its meta key is absent;
  `FHIRSMITH_PROTO_SKIP=name,...|all` makes a reader ignore structures (used to measure each one with one
  binary on one file). The sidecar and the fallback code are not removed.
- `bitmap.rs` `encode` / `encode_with`: a CRoaring portable encoder.

## Variant B (renumbered ids): not pursued

Dropped by the owner's decision during the task: renumbering concept ids into a listing order trades
request shapes against each other (pages listed in that order read contiguous rows; descendant sets, which
are contiguous id ranges under today's depth-first numbering, become scattered, so every is-a / ECL set is
larger and slower to decode), with no traffic pattern to choose by. Nothing of B was built or measured. Two
numbers from this task bear on it: today's descendant sets are already near-intervals (SNOMED CT 59.3% of the
135,030 stored descendant sets are one run of consecutive ids, LOINC 96.0% of 55,847; `logs/intervals.txt`),
which is what renumbering would give up; and the gain B was after for pages is had without renumbering by
packing concept rows by stored rank (`ix_concept_page`, below: a 5,000-row SNOMED CT is-a page reads its
rows in 0.90 ms instead of 1.72).

## (a) DDL, encodings and meta keys of variant A (additive; ids unchanged)

All tables are optional; a reader that does not know one ignores it (the Rust reader before this branch, and
the JS reader as read, open the copies; the JS compatibility tool was not run on them, see "Not done").
Integers little-endian; texts UTF-8 with a u16 byte length (no text in these files exceeds 65,535 bytes; the
converter fails rather than truncate).

```sql
-- 1. Search names: the names a text search scores, one row per (language, concept).
--    lang = lower(coalesce(item.language,'en')) up to the first '-'.
--    Rows: the served system's items with kind = 0 or a use (SNOMED CT: active items only; LOINC:
--    without RELATEDNAMES2, which no search scores). names = per item, in item id order:
--    u8 flags, u16 length, text. flags: 1 active, 4 SNOMED CT significant (the first active FSN per
--    concept and raw language tag, and active synonyms with rank <= 1: the names an expansion carries),
--    8 SNOMED CT FSN or synonym, 16 the item has a language tag.
CREATE TABLE ix_search_names (lang TEXT NOT NULL, concept_id INTEGER NOT NULL, names BLOB NOT NULL,
  PRIMARY KEY (lang, concept_id)) WITHOUT ROWID;
-- meta ix.ix_search_names.format = 'search-names/1'

-- 2. Concept pages by stored rank: row `page` holds the concepts of ranks page*64 .. page*64+63
--    (ix_order rank, the edition's listing order). Per slot: u8 flags (1 present, 2 active, 4 display,
--    8 status); when present u32 concept id, code, [display], [status]. status = LOINC STATUS (the first
--    active STATUS literal by value, as the expansion reads it); none for other systems.
CREATE TABLE ix_concept_page (page INTEGER PRIMARY KEY, data BLOB NOT NULL);
-- meta ix.ix_concept_page.format = 'concept-page/1'

-- 3. RxNorm name postings: every word of every concept's display and English atoms, archived concepts
--    included (this server's tokenizer and English stemmer, text_search.rs words / stem); ids = the
--    concepts, Roaring portable, run-optimised.
CREATE TABLE ix_name_word (word TEXT PRIMARY KEY, stem TEXT NOT NULL, ids BLOB NOT NULL) WITHOUT ROWID;
CREATE INDEX ix_name_word_stem ON ix_name_word(stem);
-- meta ix.ix_name_word.format = 'name-postings/1'

-- 4. The whole-edition walk FHIRsmith lists a whole SNOMED CT / LOINC include in when the compose is
--    not handed to the provider: from the roots (SNOMED CT: active concepts without a parent; LOINC:
--    every concept), depth first, children in concept id order. ix_order rows (1,024 u32 a block):
--    name 'usual', and 'usual.active' where the active concepts are not all of it (LOINC).
-- meta ix.ix_order.usual.format = 'walk-children-by-id/1'

-- 5. Stored sets and lists.
CREATE TABLE ix_named_set (name TEXT PRIMARY KEY, card INTEGER NOT NULL, data BLOB NOT NULL) WITHOUT ROWID;
--    'rxnorm.searchable': concepts with a SUPPRESS literal and a TTY other than SY (Roaring portable)
-- meta ix.ix_named_set.format = 'named-set/1'
--    ix_order 'aliasOwners': the concept of each resolving identifier that is not a concept code,
--    ascending, one entry per alias (NDC: 689,093)
-- meta ix.ix_order.aliasOwners.format = 'alias-owners/1'

-- 6. Reverse maps.
CREATE INDEX mapping_target ON mapping(system, code);
-- meta ix.mapping_target.format = 'index/1'

-- 7. Open-time scans as meta keys (JSON):
--    mapping.systems           [[system, property_id|null], ...]  (SELECT DISTINCT system, property_id FROM mapping)
--    identifier.resolves       [1|2, ...]                         (which resolves kinds the identifiers have)
--    snomed.identifierModules  [[module, [scheme, ...]], ...]     (SNOMED CT; [] for Intl)
```

After the additions the converter runs `ANALYZE` on the new objects only (the builder's `sqlite_stat1` rows
are kept; no `sqlite_stat4`) and `VACUUM`.

Measured and left out of the default set (the converter can still write them: `--only`):

- `ix_concept_rank (rank INTEGER PRIMARY KEY, id, code, display, active, status)`: the native alternative to
  (2), the same rows as a plain table clustered by rank. Not within 10% of the pages (table below), so the
  custom encoding is kept.
- `ix_search_name (lang, concept_id, item_id, flags, text) WITHOUT ROWID`: one row per name, the native
  alternative to (1). LOINC "glucose" 6.08 ms against 5.32 with one row per concept, RxNorm "acetaminophen"
  10.21 against 8.59 (run `e2`): more than 10% apart, so (1) keeps a row per concept with the names packed.
- Display texts read from (1) for a `display regex` with no literal (`FHIRSMITH_PROTO_DISPLAY_REGEX=on`):
  154 ms a request against 11 ms from the kept table (first request 158 against 532). Off.

The Roaring encoder (`bitmap.rs encode_with`) reproduces every stored blob of the four files byte for byte:
`ix_set` 223,662 / 64 / 824,100 / 329,383 of as many (LOINC / NDC / RxNorm / SNOMED CT) with run
optimisation, `ix_word` 258,701 / 0 / 26,086 / 109,041 without it (the builder serialises `ix_word` postings
without `runOptimize`; `logs/check-encoder.txt`). So the sizes of new Roaring blobs are what the JS builder
would write.

## (b) The 22 derived structures under variant A

| # | Structure | Under variant A |
|---|---|---|
| 1 | Edition sidecar `.fssc` | Its reads replaced in part: page rows (code, display, activity, LOINC status) from `ix_concept_page`, search names from `ix_search_names`. Code -> id stays the `concept_code` index (as fast as the sidecar's search, task 163). The sidecar is still faster on every headline request (section c) |
| 2 | RxNorm name postings | Gone: `ix_name_word` (1.2-1.7 s of a start thread and 18 MiB saved; costs up to 0.3 ms on a multi-word listed text filter, see (c)) |
| 3 | RxNorm code rank | Removed in 164 |
| 4 | Edition name languages | Removed in 164 |
| 5 | LOINC search names by language | Gone: `ix_search_names` (the start thread now makes them only for LOINC 2.81 and 2.82, not converted) |
| 6 | Decoded stored rank | Still decoded (file holds it); now also read by the concept-page path |
| 7 | SNOMED CT search default | Unchanged (one string) |
| 8 | Alias owners | Gone: `ix_order` aliasOwners, read whole at first use like the rank (first NDC 11-digit page 600 -> 72 ms) |
| 9 | Whole-edition walk | Gone: `ix_order` usual / usual.active |
| 10 | SNOMED CT folded names | Left out: built only when the file has no `ix_word` (`folded_candidates` is reached only with `indexed_ids` none); every SNOMED CT edition installed has `ix_word`, so it is never built today |
| 11 | Map targets | Gone: index `mapping_target` |
| 12 | Identifier-scheme modules | Gone: meta `snomed.identifierModules` (Intl has none; not exercised by a file that has some) |
| 13 | RxNorm live concepts | File holds it (decoded SUPPRESS set) |
| 14 | RxNorm searchable concepts | Gone: `ix_named_set` rxnorm.searchable (decoded once a reader, as #13) |
| 15 | Display texts (`display regex`, no literal) | Still needed: reading 534,402 rows of names from SQLite per request is 14x the kept table (above) |
| 16-19, 21 | id maps, filter sets, listed ordinals, resource ids, digests | Stay (two files, request or resource) |
| 20 | Open-time scans | Gone: meta `mapping.systems`, `identifier.resolves` |
| 22 | Code constants | `IDENTIFIER_SCHEMES`, `LOINC_MAPS` left as code: constants, not derived from a file |

## (c) Measurements

Method: the servers of a batch run together (`scripts/serve.sh`: CPUs (1,7), (3,9), (4,10), SCHED_IDLE
spinners, client on CPU 2), on the replay manifest with the four copies replacing the installed files for
variant A, answer reuse off. Numbers are warm medians of rounds 2+ in ms unless marked "first" (round 1, the
first time the server sees the request). Every batch was run twice with the servers' CPUs swapped, and a
difference is called real only when both runs show it. The noise floor is about 10% on 1-2 ms requests and
depends on the CPU slot (the same binary on the same file differs by up to 15% between slots: runs `e5`,
`e6`, `p1`/`p2`). "main" is `11a518d`; "A" is the branch on the converted copies; "A off" is the same branch
binary on the installed (unconverted) files, i.e. today's derived structures, which isolates the format from
binary layout (runs `g1`/`g2`). Cold JS is task 163's run `a2` (JS `5ae37b26`, expansion cache off).

**Answers.** All bodies of A equal main's / A off's: task 148's 413 and task 149's 406 requests and the 71
ECL expressions, in four batches (`f1`-`f4`, `g1`, `g2`; the one differing body is `sess-start-100k`, whose
session id is random, as on main against main); the 47 requests of `reqEX.json` (headline plus the shapes of
the structures, runs `e3`, `h1`, `h2`); the replay corpus R4 3,534 calls and R5 206 calls of main
(installed files) against A (copies): 0 differ after normalisation (`logs/replay-cmp-r4.txt`, `-r5.txt`).

### Headline requests (remaining-slow.md section E), runs h1 / h2

| request | main, sidecar off | main, sidecar on | A | cold JS |
|---|---|---|---|---|
| SNOMED CT is-a 64572001, page of 1,000 | 1.79 / 1.76 | 1.33 / 1.25 | 1.59 / 1.65 | 27.2 |
| SNOMED CT is-a 64572001, page of 5,000 | 6.49 / 6.05 | 4.02 / 4.08 | 5.64 / 5.42 | |
| SNOMED CT root is-a, count=10000 | 14.08 / 14.86 | 9.20 / 8.45 | 10.29 / 10.89 | 170.5 |
| SNOMED CT root is-a, count=5000 | 8.39 / 7.88 | 5.39 / 5.01 | 6.43 / 6.71 | 93.1 |
| LOINC whole system, 1,000 rows | 7.86 / 8.08 | 5.29 / 4.79 | 6.33 / 6.08 | 29.8 |
| RxNorm whole system, 1,000 rows | 7.60 / 7.62 | 5.45 / 5.33 | 7.25 / 7.46 | |
| LOINC text "glucose" | 6.50 / 6.63 | 4.10 / 4.11 | 5.51 / 5.52 | 65.1 |
| RxNorm text "acetaminophen" | 10.16 / 10.62 | 6.57 / 5.69 | 8.81 / 8.71 | |
| SNOMED CT text "diabetes" | 1.48 / 1.45 | 1.15 / 1.09 | 1.35 / 1.39 | |
| SNOMED CT is-a 404684003, page of 1,000 | 2.19 / 2.12 | 1.54 / 1.41 | 1.88 / 2.07 | 23.7 |

(Cold JS where task 163 recorded the same request in task 148's set; the E requests are not all in it.)
A is 1.02-1.37x faster than main without the sidecar on all ten (main 1.3-1.9x the sidecar) and 1.1-1.5x slower than the sidecar.

### Each structure: benefit and cost

Same binary on the same converted file, one structure ignored with `FHIRSMITH_PROTO_SKIP` (runs `k1`/`k2`,
25 rounds), or the request classes that only that structure serves in `g1`/`g2`:

| structure | size added (SNOMED CT / LOINC / RxNorm / NDC, MiB) | build | faster | slower |
|---|---|---|---|---|
| `ix_concept_page` | 34.5 / 19.6 / 23.8 / 97.8 | 0.15-0.43 s | every page of rows listed by rank: is-a 64572001 c1000 2.12/2.60 -> 1.77/1.53; root count=5000 8.64/7.95 -> 5.44/6.01; LOINC whole c1000 8.65/8.25 -> 6.07/6.31, c10000 85.6/83.9 -> 65.3/66.6; RxNorm whole c10000 65.5/66.2 -> 58.5/59.8; 39 of the 890 requests are >1.1x faster in both runs with all structures (A off -> A), most of them pages | none after the reader's rule (read pages only for a page kept for its displays, at least 3 wanted rows a page read; the first version read pages for 100,000-concept imports too and was 1.06-1.22x slower there, fixed). NDC: no request reads 64+ NDC rows in rank order, so its 97.8 MiB buys nothing measured |
| `ix_search_names` | 76.4 / 75.2 / 35.9 / - | 0.4-1.1 s (+0.2-1.6 s to read the items) | LOINC "glucose" 6.98/8.18 -> 6.24/5.87; RxNorm "tablet" 81.3/79.4 -> 68.9/70.0, "digit" 79.3 -> 66.9; replaces #5 (LOINC English names on the start thread, 0.4 s an edition; other languages on first use) | LOINC Chinese text (`lnc-text-zh`) 2.29/2.21 -> 4.24/3.79 inside the mixed 148 batch (1.7-1.85x); 2.37 against 2.47 when sent alone warm (run `tr5`), so the difference is the stored rows being cold in the process's caches among other requests, where the kept list was always in memory |
| `ix_name_word` (RxNorm) | - / - / 5.8 / - | 1.3 s | start: RxNorm name postings no longer built (1.67-1.72 s on a start thread, 18 MiB) | listed RxNorm text, two words: 1.29/1.30 -> 1.60/1.44 (min, 1.11-1.24x); one word 1.66-1.67 -> 1.69-1.72 (within noise) |
| `ix_order` usual | 1.6 / 2.2 / - / - | 36-76 ms | first whole SNOMED CT walk past 20,000 rows 69-78 -> 2.5 ms, LOINC 33-34 -> 4.2-4.6; 1.46 / 0.98 MiB of process memory | warm: offset 0 equal, offset 300,000 1.47 -> 1.34, offset 50,000 1.27/1.28 -> 1.60/1.50 (min; 1.17-1.25x, +0.3 ms) |
| `mapping_target` | - / 0.7 / - / - | 8 ms | first reverse `$translate` 10.3/18.4 -> 0.9 ms; JS's reverse statement (store.js:1085, `WHERE m.system = ? AND m.code = ?`) scans `mapping` today and would use it with no code change | warm 0.43/0.42 -> 0.44 (within noise) |
| `ix_named_set` rxnorm.searchable | under 0.1 MiB (RxNorm) | 1 ms | first RxNorm whole-system text search (0.5 ms warm cache, 15 ms cold, task 164) | none measured |
| `ix_order` aliasOwners | - / - / - / 3.0 | 0.5 s | first NDC 11-digit page `ndc-11digit-o500k` 600 -> 72 ms (2.6 MiB) | none measured (warm 68.6 -> 69.1-69.5) |
| meta keys (#12, #20) | bytes | ms | open of NDC: the identifier probe (19.6 ms of a 19.6 ms open, task 164) | none |

Whole files (dbstat, MiB): SNOMED CT 835.5 -> 948.0 (+13.5%), LOINC 943.7 -> 1041.4 (+10.4%), RxNorm
295.1 -> 360.6 (+22.2%), NDC 1243.5 -> 1344.3 (+8.1%). Conversion, all structures, VACUUM included: SNOMED
CT 8.7 s, LOINC 11.8 s, RxNorm 4.9 s, NDC 9.6 s (`logs/convert-*.txt`; the steps were also run separately).
`ix_set` is unchanged by A (19.5 / 10.3 / 33.0 / 1.6 MiB).

Concept rows at the SQL level (`examples/format_probe.rs`, page cache warm, minimum of 20 passes; the
page is the selection's first rows in stored rank order, as the server lists it; `logs/probe-rank2.txt`):

| read | `concept` by id (today) | `ix_concept_rank` (native rows by rank) | `ix_concept_page` |
|---|---|---|---|
| SNOMED CT is-a 64572001, 5,000 rows | 1.722 | 1.852 | 0.904 |
| SNOMED CT is-a 64572001, 1,000 rows | 0.382 | 0.360 | 0.165 |
| SNOMED CT root, 10,000 rows | 3.539 | 2.729 | 1.273 |
| LOINC whole, 1,000 rows | 0.262 | 0.233 | 0.100 |
| LOINC is-a LP7786-9, 5,000 rows | 1.684 | 1.539 | 1.131 |
| RxNorm whole, 1,000 rows | 0.248 | 0.268 | 0.116 |
| 5,000 random SNOMED CT concepts (scattered) | 2.136 | 2.426 | 4.168 |
| 5,000 random LOINC concepts (scattered) | 1.981 | 2.207 | 3.669 |

A page read for few wanted rows costs about twice a row read, hence the reader's rule: pages only when the
wanted rows average at least 3 a page; a scattered selection (1.3 a page here) is read by id as today, so
it is unharmed by construction (the 5,000-code listed value set `cmp-one-include-5000-codes`: 11.96/12.33 ->
11.69/12.19; single `$lookup` / `$validate-code`: within 0.1 ms, runs h1/h2).

### The still-slower shapes of section A, scattered reads, hierarchy (runs g1 / g2, A off -> A)

| request | A off | A | sidecar on | cold JS |
|---|---|---|---|---|
| `lnc-desig-langs-c1000` | 57.8 / 56.6 | 55.3 / 57.5 | 52.7 / 53.3 | 41.3 |
| `ndc-all-o100000` | 1.13 / 1.07 | 1.20 / 1.22 | 1.03 / 1.09 | |
| `tr-inline-50000-last` | 113.7 / 133.6 | 114.2 / 115.8 | 116.3 / 119.0 | |
| `rep-property-100000` | 107.2 / 106.2 | 109.3 / 106.7 | 100.1 / 99.5 | |
| `chain10000-subsumes` | 40.6 / 39.5 | 40.1 / 40.1 | 39.8 / 38.4 | |
| `cmp-one-include-5000-codes` | 12.0 / 12.3 | 11.7 / 12.2 | 12.6 / 13.0 | 55.9 |
| `listed-10000-present` (single validation) | 4.96 / 5.09 | 4.97 / 5.15 | 4.97 / 5.02 | |
| `$subsumes` SNOMED CT deep / root (`sub-deep-root`) | 0.22 / 0.22 | 0.21 / 0.21 | 0.23 / 0.23 | |
| `sct-generalizes-deepleaf` | 0.50 / 0.48 (first 8.3) | 0.50 / 0.46 (first 0.7) | 0.43 | 1.31 |
| ECL, 71 expressions, sum of medians | 312.8 / 309.6 | 306.3 / 306.1 | 284.8 / 288.2 | 630 (task 163) |

None of the section A shapes is a per-row read the format can change (task 163's finding holds).
`ndc-all-o100000` is 0.1 ms slower in both runs without a structure on its path (10 rows: no page read);
I could not attribute it.

Requests slower than A off in both runs by more than 1.05x and 0.1 ms: 13 of 890 (`logs/all-g1g2.txt`).
Besides `lnc-text-zh` (above) they are `imp-wide-union-2/-10` (1.06-1.17x), `lnc-lang-zh-c1000` (1.07-1.17x),
`rx-in-1000-c10`, `sct-find-text-o10000`, `cmp-listed-1000`, `tr-inline-1000-last`, `tr-txres-1000-last`,
`rep-displayLanguage-1000`, `rep-property-10000`, `rep-unknown-param-10000`, `vs-many-params`. Most do not
reach a new structure at all (parameter parsing, single validations); two of them sent alone warm on both
servers (`rx-in-1000-c10` 3.90 -> 3.55, `sct-find-text-o10000` 6.62 -> 6.49, run `tr7`) were not slower. I
read them as the noise floor plus the cost of a larger mapped file among mixed requests, not as a structure's
cost, but I cannot prove it below 10%.

### Start and memory

Time from start to the first answer: 1-2 s on every server (the manifest's package store already built).
Start-thread work: main / A off "RxNorm name postings ready in 1.67-1.72 s" and "LOINC English search names
of 3 editions ready in 1.77-1.82 s"; A: postings 0 s, LOINC names of the 2 unconverted editions in 0.72-0.93
s. Resident memory after a batch (VmHWM / RssAnon, kB): task 149 `batch` area A off 843,508 / 304,512 and
826,588 / 287,420, A 814,188 / 265,556 and 818,592 / 269,828, sidecar 933,976 / 283,500; task 148 chunk 0
1,240,840 / 549,504, A 1,273,908 / 560,868 (the large SNOMED CT pages and expansions dominate there). After
the R4 corpus: main 712,600 / 297,116, A 710,384 / 274,276.

### SQLite features (the coordinator's list)

| feature | result |
|---|---|
| `page_size` 4k / 8k / 16k with VACUUM | No gain: the headline requests on the three files differ by less than the CPU-slot noise and 4k is best or equal on all 14 compared (runs `p1`/`p2`, servers rotated); sizes 948 / 947 / 957 MiB (SNOMED CT), NDC 1344 / 1369 / 1399. Keep 4096 |
| `ANALYZE` statistics | The files already carry `sqlite_stat1` and no `sqlite_stat4` (the builder drops stat4: with it SQLite re-plans a statement on every bind, schema.sql). The converter adds stat1 rows for its objects only. Both readers' SQLite have STAT4 compiled in (Rust links the system SQLite 3.54.1; better-sqlite3 12.11.1 bundles 3.53.2, `SQLITE_ENABLE_STAT4`); not recommended for the reason above. Not measured further |
| `immutable=1`, mmap | The Rust reader already maps the whole file (`mmap_size` 2 GiB) and takes the shared lock once (`locking_mode=EXCLUSIVE`), which is what `immutable=1` saves per statement; not measured separately |
| `WITHOUT ROWID` clustering | Used: `ix_search_names` (lang, concept), `ix_name_word`, `ix_named_set`. The native row-per-item and row-per-concept-by-rank tables were measured and lost by more than 10% to one packed value per key (above). `link` (subject, property, group, target, active) and `ix_in` (target, property, ...) are already clustered the way they are read; `literal` likewise. `STRICT`: changes no read; not tried |
| covering / partial / expression indexes | `mapping_target` (kept). Others not needed: code -> id is already a covering index (`concept_code`), designations are read through `item_concept` (a covering index on (concept_id, language, use, active) was not tried; the per-concept names row replaces that read for searches) |
| FTS5 in place of word postings | Does not apply without changing answers: the server's words are letters/marks/numbers with Latin/Greek/Cyrillic accents folded (`text_search.rs words`) and its stems are its own English stemmer and Snowball for 9 languages; FTS5's `unicode61`/`porter` tokenizers fold and stem differently (Porter v1 English only), and matching "every word whose stem is the query's stem" needs the stem as a colocated token, i.e. a custom tokenizer, which better-sqlite3 cannot register from JavaScript (no FTS5 tokenizer API). Prefix queries (`word*`) would match the prefix half. The trigram tables cost: `ix_text_item` 210 / 447 / 75 / 186 MiB and `ix_text_display` 51 / 34 / 42 / 186 MiB (SNOMED CT / LOINC / RxNorm / NDC); both are read (display equality, FTS fallback, regex narrowing, ECL term filters); whether both are needed was not tested |
| incremental blob I/O | Not needed for orders: `ix_order` is already 1,024 entries a row, so a slice reads one or two rows. rusqlite's `blob` feature is not enabled; better-sqlite3 has no incremental blob API. Roaring blobs are already read in place without materialising (`bitmap.rs` is a borrowed reader over the value SQLite hands out) |
| intervals for hierarchy | Roaring run containers already store a one-run descendant set as one interval (SNOMED CT 59.3%, LOINC 96.0% of the sets). A stored (first, last) would answer exactly only those, and the bitmap probe they replace costs nothing measurable: `$subsumes` is 0.18-0.22 ms a request in total. Not added. A stored ancestor closure for the recursive ancestor walks: the requests that walk (`sct-generalizes-deepleaf`, `lk-sct-deep-parents`) take 0.36-0.50 ms warm; not added |
| R-tree, `PRAGMA optimize` | R-tree: nothing to index by ranges once intervals do not pay. `optimize` writes statistics; the files are read-only |

## (d) What the JS builder and reader would need

From task 164's audit (`task164/js-reader.md` sections 5-6) and the JS checkout `task160/js` (read only):

- **Builder** (`tx/importers/sqlite-v2`): DDL in `schema.sql` `@ix` (and `mapping_target` in
  `@fact-indexes`); rows written by `indexes.js buildIndexes` after `rank` exists (for SNOMED CT `rank` is
  computed by `indexes.js` itself; for LOINC it is derived-by-importer, `import-loinc-v2.module.js
  writeOrders`, so the concept pages are written after it); the usual walk is a DFS over the is-a children
  in id order (as `orders.js` builds `walk`, children ordered by id instead of release order); search names
  from `text-index.js eachSearchName` (l.74-93) with this format's rules, which differ from JS's present
  ones for RxNorm (JS: only concepts with SUPPRESS and `item.text`; here every served item, archived
  included) and need the SNOMED CT "significant" flag (the names cs-snomed lists); `verify-indexes.js`
  (l.14, l.39: it rebuilds `ix_*` tables and lists leftover `ix_*` names) must know the new tables;
  `layers.js fillLayer` runs the `@ix` DDL for supplement layers, so either the layers get the tables or the
  reader must not expect them there (the Rust reader only uses them on a native edition with its meta key).
  Tests: `sqlite-v2-builder.test.js` l.214-224 (byte-identical rebuild of `ix_set`) unaffected; the
  `ix_order` name lists in `sqlite-v2-sct-from-cache.test.js:158-193` and `sqlite-v2-loinc-classic.test.js:97-105`
  gain `usual`, `usual.active`, `aliasOwners`. The Roaring blobs need `runOptimize` before `serialize`
  (as `sets.js serialize`).
- **Reader** (`tx/sqlite-v2`): `store.js conceptRows` (l.732) and `provider.js _loadRows` (l.192) read
  `ix_concept_page` for a page in rank order (the rank array is in `orders.js`); `text-index.js searchNamesOf`
  (l.96) and its callers read `ix_search_names`; `text-index.js rxSearchable` (l.493) reads
  `ix_named_set`; the whole-include walk reads `ix_order usual`; `store.js:402` (`hasCodeIdentifiers`) can
  read `identifier.resolves`. `mapping_target` needs no reader change. `ix_name_word` would need JS to adopt
  this server's tokenizer and stemmer (`text_search.rs`); otherwise it is a table only one server reads,
  which FORMAT-COMPAT.md's rule does not allow for behaviour, and the cleaner proposal is to extend RxNorm's
  `ix_word` rows to archived concepts and displays under `text-match/1` (whether `text-match/1` equals this
  server's rules was still not checked).
- **Version**: the additions are all optional and named by `ix.*` / other meta keys, which neither reader
  refuses (JS refuses unknown `behaviour.*` keys only, store.js:136); `format` stays `tx-terminology/1`.

## (e) Recommendation

Propose to the shared format, each on its own:

1. **`ix_concept_page`** (by stored rank) for SNOMED CT, LOINC and RxNorm: the largest gain (every page of
   1,000+ rows listed in rank order 1.1-1.6x faster), no measured shape slower once the reader reads
   pages only for dense pages of displayed rows, +2-8% file size. Not for NDC (97.8 MiB, nothing reads it).
2. **`mapping_target`**: first reverse `$translate` 10-18 -> 0.9 ms, JS gains without code, 0.7 MiB.
3. **`ix_order` aliasOwners, `ix_named_set` rxnorm.searchable, the meta keys**: small, no cost measured;
   they remove first-request and open-time work (NDC 600 -> 72 ms).
4. **`ix_search_names`**: LOINC and RxNorm text 1.1-1.2x faster and the LOINC per-language kept lists gone,
   at +8-12% file size; but LOINC Chinese text was 1.7-1.85x slower inside the mixed batch (equal alone).
   By the 1.05x rule it fails on that shape; my reading is to propose it with that number stated.
5. **`ix_order` usual**: first whole walk 70-78 -> 2.5 ms and 1.5 MiB less memory; one warm shape 0.3 ms
   (1.2x) slower. Fails the rule narrowly; owner's call.
6. **Not** `ix_name_word` (Rust-only rules; 0.15-0.3 ms slower on multi-word listed text) and not display
   texts from names (14x slower than the kept table).

With 1-5, without a sidecar, the headline requests are 1.1-1.5x the sidecar (main: 1.3-1.9x).
**Can the sidecar be deleted?** Under variant A as recommended: what it still wins is 0.3-4 ms on pages of
1,000-10,000 rows and 1.5-4 ms on LOINC/RxNorm text searches (the sidecar also keeps names in memory, which
is why it does not show the mixed-batch slowdown), at 4.8 GiB of private files and a 60 s first start (task
162). I would delete it once the format carries (1) and (4); keeping it opt-in until then costs nothing.

## Not done

- Variant B (dropped by the owner during the task).
- The JS compatibility tool (`tools/js_edition_compat.py`) on the converted copies: its run was refused by
  this session's permission policy; that the JS reader ignores the additions is read from its code, not run.
- Byte-for-byte rule check of `text-match/1` against this server's word and stem rules (needed before
  `ix_name_word` could become `ix_word` rows).
- A covering index for designations, `STRICT` tables, and whether both trigram tables are needed.
- `snomed.identifierModules` on an edition that has identifier schemes (SNOMED CT LOINC Extension), and the
  prototype on LOINC 2.81/2.82 and the other SNOMED CT editions.
