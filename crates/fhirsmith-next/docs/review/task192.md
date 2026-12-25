# Task 192: one shared struct per edition for the lazily built structures

Branch `task192-edition-shared`, from main `93d72d1`.

## Outcome

- `edition::EditionShared` (src/edition.rs) holds everything derived from an edition's file on
  first use and shared by its pooled readers:
  - `rank` (stored `ix_order` rank), `alias_owners`, `whole_walk`, `link_csr` (ECL graph)
  - `map_targets` (implicit map targets), `folded_names`, `rxnorm_names` (RxNorm postings),
    `language_names` (LOINC search names by language)
  - `search_default` and `identifier_modules` (SNOMED CT). These two were on `Source` only;
    they now sit with the rest.
- `Source` owns one `Arc<EditionShared>`. `Readers::take` gives each new reader one clone
  (`reader.shared = source.shared.clone()`). Before, eight fields were copied one by one.
- `Edition` has one `shared` field instead of eight. `cpt.rs` and `format1.rs` build it with
  `shared: Default::default()`.
- Removed: the type aliases `FoldedNames`, `RxnormNames`, `LinkCsrSlot`, `LanguageNames` and the
  `Arc` inside `MapTargets`.
- `LanguageNamesOf::ready_or_make` now takes `&self` instead of `&Arc<Self>`. It never cloned
  the `Arc`.
- The stored-rank builder was written out at six sites, and a seventh time as
  `rxnorm_code_rank`. It is now one method, `Edition::stored_rank` (the old
  `rxnorm_code_rank` renamed), and the six sites call it. Same get / set / unwrap.
- Adding a lazy structure now means one field in `EditionShared` and its builder where it is
  read. `Source`, `load.rs` and `readers.rs` do not change.
- Size: 14 files, +127 −157, net −30 lines. Test edits are a few lines either way:
  `refine.rs`, `readers.rs` and `search.rs` now swap `shared` instead of one slot.
- Not moved: the pool-level `NativeFilters`, `DisplayTexts` and ID maps in `Readers`. They are
  keyed by edition path inside one reader pool and bounded across editions, so they are not
  per-source fields. Also not moved: the per-reader `RefCell` caches (`live`, `searchable`,
  `filters`, `probe_bits`). They are per connection, not shared.

## How each structure is built (unchanged; inventory)

- Can be built twice by two concurrent first requests (check `get().is_none()`, build, then
  `set`; the first `set` wins and the other copy is dropped). Answers are the same either way:
  - `rank` (`stored_rank`)
  - `alias_owners`
  - `whole_walk`
  - `map_targets`
  - `search_default` (in `catalog.rs`)
  - `rxnorm_names`: get, build, `get_or_init`. The start-up warm thread usually builds it
    first.
- Built once; concurrent callers wait:
  - `identifier_modules` (`OnceLock::get_or_init`)
  - `folded_names`: the `Mutex` is held during the build; the slot is retried if a build is
    cancelled.
- Built once; concurrent callers do not wait:
  - `link_csr`: `try_lock` on `building`. Others take the SQL path, and a cancelled build is
    not kept.
  - `language_names`: an entry in a mutex-guarded map marks a build in progress; searches
    before it is ready read names by SQL.
- The difference is left as it is. The brief excludes changes unless a test shows a bug, and
  none of the build-twice cases changes an answer.

## Answers

- Main (`93d72d1`, built from `git archive`) and branch release servers were run one after
  the other on 127.0.0.1:19292. Editions: SNOMED CT International 20260701, LOINC 2.83,
  RxNorm, NDC, ICD-11 MMS.
- 161 requests:
  - task 191's 149 `$expand` / `$lookup` property requests
  - 12 that build each lazy structure: three ECL refinements; SNOMED CT, LOINC and RxNorm
    text filters; deep pages of whole RxNorm, LOINC and SNOMED CT and of `<<404684003`; a
    SNOMED CT -> LOINC `$translate`
- Every body was byte-identical (`diff -rq`). Scripts: `$H/task192/probe/{probe,answers}.sh`.

## Timings

- Setup: fresh server for each round, on a quiet machine (load about 1-1.5), under the heavy
  lock. Each first request is sent after the start-up warm threads have logged done.
- First request that builds a lazy structure: `<< 404684003 : [2..*] 363698007 = *`, count
  40 (builds the ECL link graph). 10 rounds each, in two runs of 5 with the order swapped:
  - main: 267, 270, 270, 270, 271, 271, 278, 281, 297, 299 ms (median 271)
  - branch: 260, 263, 265, 267, 268, 277, 286, 287, 292, 294 ms (median 273)
  - In each run the binary started first in a round was a little faster. No direction
    between main and branch.
- A second refinement on the built graph (`[3..*]`): 3.1-3.8 ms on both.
- First SNOMED CT text filter: 0.9-1.2 ms on both.
- Warm `$expand` `<<404684003`, 1,000 rows: both servers up at once, 2 warm-ups, 9 runs
  alternating.
  - Run 1: main 1.0 ms, branch 1.0 ms.
  - Run 2: main 1.1 ms, branch 1.0 ms.

## Checks

- Verified by running:
  - `cargo fmt --check`
  - `cargo clippy --release --all-targets -- -D warnings`
  - `cargo test --release --locked`: 538 pass, 0 fail
  - Ignored tests touching the moved structures, with `FHIRSMITH_EDITION_DIR` set to the
    fixtures: `edition::ecl::refine` (including the four-reader concurrent CSR test and
    `csr_matches_sql_on_snomed_intl_refinements`) and
    `kept_search_names_rank_as_the_statement_does`. 6 pass.
  - The answer probe and the timings above.
- Inferred by reading, not run:
  - Laziness and build points are unchanged: every builder is the same code, reading
    `self.shared.x` where it read `self.x`.
  - Sharing is unchanged:
    - Before, every slot was an `Arc` cloned from `Source` into each pooled reader.
    - Now one `Arc` is cloned, and `Source` already lived in the catalog's `Arc<[Source]>`.
    - Readers opened outside the pool (CPT, the LOINC names thread, tests) get a default,
      unshared `EditionShared`, as before.
  - The RxNorm warm-up thread now gives its private reader the whole `shared`, not just
    `rxnorm_names`. It only builds the postings.
- Not run: `scripts/gate.sh` (coordinator's).
