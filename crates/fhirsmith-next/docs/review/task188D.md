# Task 188D: expansion fact masks (task 185) and EditionIds (task 186)

Branch `task188D-mask-ids`, from `task188-review-fixes` (4398492). The review is
`$H/task188/reviews/factmask-editionids.md`. 9173fc0 is the reference: every fix below gives
the answer 9173fc0 gives. Where a test ran against 9173fc0 itself, it was built in a detached
checkout under `$H/task188D/parent`.

## The mask names everything row building reads

Test: `edition::facts::tests::masked_read_of_each_property_matches_full_read` (ignored; needs
fixtures). It reads 400 to 2,000 concepts of each fixture edition in full, collects every
property code the full read gives, and checks each one on its own. For each code it does a
masked read (`PropertyMask::Named` with that code alone) under each designation mask (None,
DialectsOnly, Significant with and without dialects, Selected, All). The masked read must show
the same values as the full read: the same filter and `native_property` projection the
expansion row writer uses.

- Editions covered: SNOMED CT test, International 20260701, US, Netherlands, UK 20230412, the
  LOINC extension, and Spain. The Netherlands and Spain editions have concepts whose FSNs carry
  different semantic tags. Also LOINC 2.83, RxNorm, ICD-11 MMS, ICF and Foundation, and NDC.
- It fails on the base branch with the moduleId mapping reverted: "property=moduleId None,
  left: [] right: [moduleId ...]".
- It passes with every other `add_name` mapping as it stands. I found no other wrong name.
- Not covered by a fixture:
  - OMOP. The `tests/omop_unii.rs` file is synthetic. OMOP's `add_name` path is the generic
    `add_catalog`.
  - CPT-shaped editions. `read_facts_masked` returns `cpt_bulk` (the full read) for CPT
    whatever the mask, so a masked read is the full read.

## Findings

1. **ICD-11 `designation` selector drops the preferred title equal to the display. Confirmed
   and fixed.**
   - Test: `icd11_designation_selector_keeps_the_title_equal_to_the_display`
     (tests/editions.rs). Rows with `designation=es` must equal the rows without a selector,
     with only the Spanish designations kept.
   - Before the fix, Giardiasis and Tuberculosis lost `{es, preferredForLanguage, <title>}`.
   - Fix: `DesignationMask::Selected` is pushed into SQL for LOINC only. Editions with
     `keep_designation_use` read all designations, as 9173fc0 did. The now-dead
     preferredForLanguage selector SQL was deleted.
   - Cost: an ICD-11 expansion with `includeDesignations` and a `designation` filter reads
     every language's designations for each row on the page (three languages in the WHO files)
     instead of one.

2. **SNOMED CT with a supplement in force, `includeDesignations` and a `designation` filter.
   Confirmed and fixed.**
   - Test: `snomed_supplement_copy_of_a_term_is_not_used_with_a_designation_selector`. A global
     supplement repeats the existing synonyms "Heart attack" and "Myocardial infarction".
   - Before the fix, the `designation=en` rows listed an extra "Heart attack" designation that
     the unfiltered rows do not have.
   - Fix: `Selected` on SNOMED CT now reads all terms (`DesignationMask::All`). Before, it read
     only the significant ones. SNOMED CT gets `Selected` only when a supplement is in force,
     so only that case changes. This is what 9173fc0 did (`Names::All` whenever layers were in
     force).
   - Cost: those requests read and rank all of each row's terms, not just the FSN and the
     preferred synonyms.

3. **Cross-edition compose with an include over 600,000 codes fails with 422. Confirmed and
   fixed.**
   - Test: `compose_of_an_import_and_a_large_system_of_another_edition_pages`
     (tests/omop_unii.rs). It builds a synthetic file of 600,001 codes. The `file()` builder now
     inserts in one transaction.
   - Before the fix, `[{system:big},{valueSet:[UNII vs]}]` gave 422 "Composition requires
     materializing more than 600000 keys".
   - The review's NDC shape does not reach this path: NDC has aliases, so
     `native_edition_identity` is None.
   - Fixes:
     - `direct_compose` first works out where each include's codes come from without listing
       them (`clause_source`/`node_source`, each value set decided once). It declines before
       listing anything when an include can never be listed there (listed concepts, an
       unresolved system), or when two includes come from different editions.
     - A too-costly error from listing one include makes `direct_compose` decline, so the
       per-include path pages as before. This covers includes whose source is not known before
       listing (`system` plus `valueSet`), the third shape in the test.
   - Cost: for a compose that does go through `direct_compose`, it now makes one
     `native_edition_identity` lookup per leaf include first. An include over 600,000 codes
     whose source is unknown beforehand is listed once to the bound and then left to the
     per-include path.
   - A first version without memoization made the 2^24-path import diamond in
     `answers_task154` take 63 s. The memo fixed it.

4. **`semanticTag` on multi-language SNOMED CT editions. Not reproducible.**
   - `lookup_order` sorts by (display-relation position for rank 0, else a rank bucket; item).
     FSNs never get a display-relation position: `preferred_in` is built only from synonym
     candidates. So among FSNs the order is (rank, item), the same as the masked reads.
   - The only exception is an edition with no display relation, where ranks 0 and 1 tie, and
     no fixture has one.
   - The property test above compares semanticTag under every mask on the Netherlands (320,000
     concepts with FSNs of different tags) and Spain (480,000) editions, and both match.

5. **An exclude of a value set inside a run of filter includes. Confirmed and fixed.**
   - Test: `exclude_of_a_whole_snomed_value_set_removes_what_it_expands_to`. Include: SNOMED CT
     test edition `inactive = true`. Exclude: a value set of the whole edition.
   - 9173fc0 (run) and FHIRsmith `expand.js excludeValueSet` remove the value set's expansion,
     the active codes, so the 7 inactive codes stay. With task 186 they were all removed,
     because membership accepts inactive codes.
   - Fix: deleted the `excluded_import_bits` branch from `plan()`, which goes back to
     `excluded_import_codes`. Deleted `Excludes::extra_bits` and the `page()` branch that used
     it.
   - `exclude_clause_bits` (`direct_compose`/`node_edition_ids`) keeps `excluded_import_bits`:
     for composes that import value sets, 9173fc0 took the per-include path, which tests
     membership. A run of 9173fc0 gives the same answers.
   - Cost: a run of filter includes less a value set lists that value set's codes as strings,
     at most 100,000, and maps them back to IDs, as 9173fc0 did.
   - `page_union_excluding_ids` now always gets `None` for its extra-bits argument. I left its
     signature alone because 188C is editing `src/catalog/selection.rs`. It can be removed
     there.

6. **LOINC `skip_related_names` before the `distinct` text check. Not reproducible.**
   - The order only matters for a LOINC edition with `distinctDesignationTexts`.
   - No fixture or converter sets that: only RxNorm has it, and `skip_related_names` is
     LOINC-only.
   - The new SQL also leaves related names out before the Rust check runs.

## EditionIds test gaps

- The existing synthetic test (`edition_ids_compose_unions_intersections_diamonds_excludes_and_ordering`)
  checked nothing. The synthetic edition had no `ix_set` literal sets, so every `CLASS = x` and
  `SCALE_TYP = x` filter selected nothing, and the test compared empty with empty.
  `make_synthetic_edition` now indexes its literals (`index_literals`), and the test still
  passes on non-empty sets.
- New: `edition_ids_composes_match_sql_membership`. It checks members (version and code), row
  count and total against plain SQL over the edition files, with activeOnly false and true.
  Cases:
  - imports of one edition
  - imports of another system
  - an import plus a system of another edition
  - imports of two editions (two versions)
  - a supplement in force
  - an exclude of another version, and of its own version
  - imports less an imported value set
  - a filter less an imported value set
  - an exclude of a value set of another version
  - an exclude of listed codes
  - a whole-system import less a value set, and a whole-system import plus a filter
- The same test was run on 9173fc0 (a port in the parent checkout) and passes there too. That
  includes the cases where an exclude of value sets leaves the total out, which 9173fc0 also
  does.
- Still `#[ignore]`: `edition_ids_matches_keys_on_snomed_and_large_page` (it needs the SNOMED
  CT fixture). It passes.

## Checks

- Verified by running:
  - every test named above, before (failing where stated) and after the fix
  - `cargo fmt --check`
  - `cargo clippy --release --all-targets -- -D warnings`
  - `cargo test --release --locked` (all pass)
  - `cargo test --release --locked --tests -- --ignored` (lib and every integration test file,
    159 pass, 0 fail). This skips `edition::search` because
    `edition::search::tests::numeric_snomed_search_keeps_description_hits_without_padding_identifiers`
    needs a fixture path (`runs/ex03-words-02/indexed`) that does not exist.
- Inferred, not run: OMOP and CPT mask behaviour (by reading code), and the "no other wrong
  name" claim for property names that no sampled concept has.
