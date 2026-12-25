# Task 188C: VCL `of` / set-valued `in`, the ECL link index (CSR), scaling_task163

Branch `task188C-vcl-csr`, from `task188-review-fixes` (4398492). The review is
`task188/reviews/csr-vcl.md`. Ignored fixture tests ran with
`FHIRSMITH_EDITION_DIR=.../editions-t1/fixtures`.

## 1. HIGH: an `of` or set-valued `in` include next to another include of one edition expanded to the whole edition

- **Confirmed.** Before the fix, `$expand` of `(http://snomed.info/sct)(22298006.parent;concept<<22298006)` answered
  422 "expansion has too many codes to produce (>10000)", because it selected all of SNOMED CT. LOINC
  `(http://loinc.org)(2345-7.COMPONENT;COMPONENT=LP14635-4)` failed the same way.
- **Tests:** `snomed_of_and_property_in_next_to_another_include` and `loinc_of_next_to_another_include` in
  tests/vcl_expand.rs, both ignored because they need the fixtures. Each part is expanded on its own, and the
  combined expression must give exactly the union. The SNOMED test covers two-part and three-part unions, two `of`
  parts, and `of` next to `^{...}`.
- **Fix:** `native_run` now refuses an include that has `ext_filters`, so such includes go through the general
  per-include path.
- **Other places that read "no filters" from `c.filters` alone** were changed to count extended filters too:
  - the single listed-codes include path (`c.has_filters()`);
  - the too-costly message recount (it counted an `of` include as the whole edition);
  - the nesting decision (finding 6 below).
- **Left alone on purpose:**
  - `excludes_closed`: an empty filter list is already "closed", which is right.
  - The CPT `walks_all` check and the UCUM/BCP-47 grammar notice: VCL `of` on those systems is not evaluated.
  - The edition_run and intersection paths: they already check `ext_filters`.
- **Cost:** none for ordinary composes. A VCL union of `of` parts no longer goes through the combined edition page.
  It takes the per-include path, which pages each part's IDs.

## 6. LOW: nesting treated an include whose only filter is extended as filterless

- **Confirmed.** Test: `an_of_include_nests_as_a_filter_include_does`.
- **Before the fix:**
  - `(cs)(mammal.origin;dog.origin)` came back flat. Both includes counted as "whole", so the "added twice" rule
    switched nesting off.
  - `(cs)(concept=animal;concept=mammal)`, which selects the same codes, nests mammal under animal.
- **Fix:** the hierarchy test (`filters.len() + ext_filters.len() <= 1`), the "added twice" test, and the `walked`
  and `whole` sets now count extended filters as filters, as FHIRsmith `canBeHierarchy` counts compose filters.
- **Effect:** this changes only the shape of `contains`, not membership.

## 7. LOW: matching a property `in` a value set ignored the member's system

- **Confirmed.** Test: `property_in_a_value_set_matches_codes_of_the_same_system`.
- **Before the fix:** `origin ^ http://example.org/vs/other`, where that value set holds codes of another system with
  the same text, selected dog and cat.
- **Fix:** in `eval_prop_in_members` and `eval_prop_in_supplement` (CodeSystem resources and supplements), parents,
  children and values of a property declared `type: code` are compared only with members of the same system or of
  no system. Other plain values (strings and the like) still compare with every member, as the edition path's
  `is_lit` does.

## 2. MEDIUM: ordinary inline composes were read in a new way

- **Confirmed** for the property `in` reading: `{origin in "http://example.org/x"}` in an ordinary ValueSet gave 422
  "Unable to find included value set". It now gives total 0 again (a list of codes, as FHIRsmith and 9173fc0 read
  it). Test: `an_ordinary_compose_reads_of_and_in_as_fhirsmith_does`.
- **Coordinator decision for `of`:** `=` carrying the R6 `_op` extension (`valueString: of`) is read as `of` in
  any compose, whatever the url. This goes beyond FHIRsmith, which reads `=`; it is recorded in docs/vcl.md and
  docs/not-implemented.md. A bare `op: "of"` is still read only in a VCL url's compose.
- **Fix:** `compile` reads `of` when the op is `=` with the extension, or when the compose is a VCL url's. It reads
  a property `in` a value set only when the ValueSet's url is an implicit VCL url (`http://fhir.org/VCL?v1=` or
  `http://fhir.org/VCL/`): asked for by that url, nested, or supplied inline with it.
- **Round trip** (`the_compiled_value_set_of_an_of_expression_expands_as_its_url`): for every expression in
  `EXPRESSIONS`, plus `(mammal.origin;dog.origin)` and `(concept<<animal;dog.origin)`, the `vcl::compile` ValueSet
  (url `cid:{n}`) expanded inline equals the expansion by VCL url, except for these five, where a property other
  than the code is `in` a value set or filter list:

| Expression | By VCL url | `cid:` ValueSet inline |
|---|---|---|
| `origin^{concept<<mammal}` | dog, cat | nothing (total 0) |
| `origin~^{concept<<mammal}` | 7 codes, not dog or cat | the whole system (9 codes) |
| `origin^http://example.org/vs/birds` | nothing | nothing (the same, by chance) |
| `origin~^http://example.org/vs/birds` | the whole system | the whole system (the same, by chance) |
| `origin^{origin^{concept<<animal}}` | dog, cat, robin, crow | nothing |

  The SNOMED and LOINC union tests also expand the `cid:` ValueSet of each union without `^`. That ordinary
  compose carries the extension, so native_run, nesting and the recount checks are exercised outside VCL urls too.
  Those checks look at `ext_filters`, which no longer depends on the url.
- **Listed codes:** an include with `concept` and an `of` filter is split, as it is for any filter, into the
  listed codes and the filter selection (their union, tx/workers/expand.js includeCodes). So the listed-codes path
  never sees extended filters. The test pins `[dog] + of(cat)` = dog, mammal.
- **Test change:** the cycle tests in `of_and_property_value_sets_errors_and_cycles` now build each cycle as a
  stored value set that imports the VCL url naming it, and still expect 400 "circularity".

## 3. MEDIUM: the link index (CSR) was built with no lock

- **Concurrent builds:** confirmed by reading the code: `get_or_build_csr` did `get`, `build`, `set` with nothing
  held. I did not build the old code to count duplicate builds.
- **Fix:** the slot is now a `LinkCsrCell`: the `OnceLock` plus a `building` mutex.
  - A request with enough candidates takes the mutex with `try_lock` and builds.
  - A request that finds another one building does not wait and does not build a copy. It takes the SQL path, which
    is the behaviour before task 184.
  - A build stopped by the building request's deadline or cancellation is still not kept. The next large request
    starts it again.
- **Test:** `readers_share_one_csr_build` (unit test, synthetic edition). While another reader holds the build, a
  reader gets the SQL path and no second copy is built; after the build, both readers see the same `Arc`.
- **Measured** with the ignored `csr_first_refinement_cost` (warm page cache, `evaluate` of the ECL alone). On SNOMED
  CT UK 20261021, the largest SNOMED edition in `editions-t1` (2.6 GB, 1.16M concepts, 11.4M link rows; index
  2.98M edges, 25.8 MiB):
  - The first refinement after start, `< 404684003 : { 363698007 = *, 116676008 = * }` (64,603 codes), takes
    **about 850 ms** (830–870 ms over 3 runs). The build alone takes 820–840 ms.
  - Later refinements take **0–4 ms**: `< 64572001 : 363698007 = << 39057004` 0–4 ms, and
    `< 404684003 : [2..*] 363698007 = *` 1 ms.
  - Before task 184, on the SQL path, the same refinements took **about 87 ms**, **0 ms** and **68 ms**.
  - Four first requests at once: one took 852 ms and built the index; the other three took 90–92 ms on the SQL path.
    Before the fix, each would have built its own copy (inferred from the code).
  - On International 20260701: the build takes 268 ms (711,006 edges, 6.7 MiB), the first refinement 273 ms, and
    the SQL path 86 ms.
- **Load time:** the first-request cost is under a second, so nothing was moved to load time. If that is wanted: at
  catalog load, start one background thread per SNOMED edition. Each thread opens its own read-only connection,
  builds the index and stores it in the shared cell. Requests before it finishes already fall back to the SQL path
  through the `try_lock`. The cost would be:
  - about 26 MB (UK) or 7 MB (International) per edition, resident from start: about 200–300 MB for the 22
    editions;
  - about 0.3–0.85 s of CPU per edition at start.

## 4. The test change in bdaadaf (tests/scaling_task163.rs)

- **Confirmed.** After the warm-up, both refinement tests ran on the index and read almost nothing, so:
  - the SQL path's "read only the named attributes" had no test;
  - nothing bounded the first request.
- **Fix:** each test now uses a catalog of its own (`fresh_catalog`), so test order does not matter. Measured on
  International 20260701:
  - **`a_refinement_reads_only_its_attributes_relations`** (SQL path): refinements with fewer than 512 candidates,
    `< 22298006`, `< 73211009` and `< 38341003` with `{ 363698007 = *, 116676008 = * }`, read 305, 227 and 213 rows.
    Their attributes have 278, 200 and 200 links; all of their candidates' links come to 1,085, 987 and 1,196. The
    bound is `rows <= links + 100`, so reading every relation, or building the index, fails the test.
  - **`the_first_large_refinement_builds_the_link_index_once`**: the first `< 64572001` refinement reads 711,033 rows
    (the index's 711,006 active refinable links and 27 more). The bound is the edition's active refinable links plus
    10,000. Later refinements read 27 rows, against the earlier bound of `links + 10_000`.
  - `sqlRows` counts the rows a statement returns. To build the index, SQLite also steps through all 4.3M rows of
    the `link` table; that is in the time above, not in the row count.
- The zero-cardinality test keeps its warm-up and so measures the index path.

## Verified and inferred

- **Gates:** `cargo fmt --check` and `cargo clippy --release --all-targets -- -D warnings` pass.
  `cargo test --release --locked` passes: 513 tests, 0 failures.
- **Ignored tests that pass:** all of tests/vcl_expand.rs and tests/scaling_task163.rs, and
  `csr_matches_sql_on_snomed_intl_refinements`, run with `--include-ignored`.
- **Inferred, not run:** that before the fix concurrent first requests each built a copy; this comes from the code.
- **Not measured:** cold-cache (first read from disk) build times.
