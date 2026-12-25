# Task 191: property names and projection in one table per edition

Branch `task191-dialect-names`, from main `f04c0ac`. Inventory and design:
`docs/design/property-names.md`.

## Outcome

- `edition::property_names::PropertyNames` (src/edition/property_names.rs) is a field of
  `Config`, filled once at open in `format1.rs`. It holds:
  - `READS`: requested name -> stored codes and computed properties, one list by system,
    plus the file's map properties.
  - `reported`: stored code -> reported name (SNOMED CT `116680003`, `module`,
    `definitionStatusId`).
  - `lookup_aliases`: SNOMED CT `module` -> `moduleId`, for `$lookup` only.
  - `always`: what every row reads.
  - `named_only`: the file's `report = named`, plus SNOMED CT `semanticTag` and
    `sufficientlyDefined`, plus every RxNorm link.
  - `hidden`: RxNorm `SUPPRESS` and the `@` links.
  - `filter_only`: NDC `kind`, ICD-11 `residual`.
  - `status`: LOINC's `STATUS` literal.
- Consumers that read the table instead of their own copies:
  - the mask (`build_prop_filter`)
  - the link and literal reads (renaming and hiding)
  - the named-only pass after the read, which replaces three `.named()` calls and RxNorm's
    per-link flag
  - `$lookup` (the `module` alias; the NDC and ICD-11 special cases are deleted)
  - the `child-of` filter (SNOMED CT's parent link)
  - the five LOINC `STATUS` sites in `facts.rs` and `typed_bulk.rs`
- The expansion fact mask was written out identically in `catalog.rs` and
  `catalog/selection.rs`. It is now one `View::expansion_mask`. `PropFilter`'s six `want_*`
  flags are now one `computed` list.
- It is a table, not a trait: every case is a name, a list of names or a flag. The value
  shaping that goes with a name stays in the read beside its SQL (for example
  `definitionStatusId` read as a boolean, and parts).
- Size, non-test source against main: about +15 lines. Code is about −20 lines; the new
  module's doc comments add about +35. The tests add +140 (`tests/property_names.rs`) and
  about +20 in `facts.rs`. That is not a decrease. I judged it flat enough to keep: about 25
  scattered name rules are now in one list, and the mask and the read cannot disagree.

## Answers

- Byte-identical to main except for the two fixes below.
- Checked on a server with SNOMED CT International, LOINC 2.83, RxNorm, NDC and ICD-11 MMS:
  149 `$expand` / `$lookup` requests with `property=` (`$H/task191/probe/probe.sh`). Each
  table name, stored codes, `*`, and a lookup without properties.
- Before the fixes (commit `13494d6`): all 149 identical to main.
- At the branch head: 145 identical. The other 4 (NDC `kind` and `*`, ICD-11 `residual` and
  `*`) differ only in leaving those two properties out. Checked by removing them from main's
  bodies and comparing.

## Disagreements found (inventory section 4)

1. **NDC `kind` / ICD-11 `residual`: listed by `$expand`, never by `$lookup`. Bug, fixed**
   (`b67fc44`, `d8362e3`, final form in the last commit).
   - FHIRsmith lists neither. NDC's expansion properties come from its `extendLookup`
     (cs-ndc.js `_propertiesFromLookup`), and ICD-11's `properties()` (cs-icd11.js:606) has
     no `residual`.
   - Both properties are now `_filterOnly` in the fact, so nothing lists them.
   - Test: `ndc_kind_and_icd11_residual_are_listed_nowhere` (tests/property_names.rs). It
     failed on the refactor commit and passes after the fix.
   - A first version dropped them from the read. That broke
     `ndc_edition_answers_eleven_digit_codes_and_lists_in_fhirsmith_order`, which reads
     `kind` from the fact, so they are marked instead of dropped.
2. **`module` on SNOMED CT served from a CodeSystem resource. Changed.**
   - Main listed `moduleId` for `module` whatever the source. FHIRsmith's resource provider
     lists a property by its own code only (cs-cs.js:1098).
   - The alias is now the edition's.
   - Test: `module_is_understood_by_a_snomed_edition_only`. It failed before `e9642cb`.
   - The NDC `kind` rule likewise now applies to the edition only.
3. **SNOMED CT `module`: `$lookup` lists `moduleId`, `$expand` lists nothing. Intended.**
   FHIRsmith does the same (cs-snomed.js:3554; expand.js matches the code). Test:
   `module_lists_module_id_in_lookup_of_a_snomed_edition`.
4. **`116680003` / `definitionStatusId` asked by stored code.** These are read and renamed,
   and nothing is listed. Unchanged; FHIRsmith knows neither name.
5. **ICD-11 expansion properties beyond `residual`.** Main's `property=*` also lists
   `blockId`, `codeRange`, `browserUrl`, `parent`, `child` and `source`. FHIRsmith's ICD-11
   `properties()` gives only `code`, `classKind`, `classificationCode` and `notSelectable`.
   This is not a disagreement between two of our sites, so I did not fix it.
   **Decided 2026-12-02 (Josh): kept as a deliberate difference from FHIRsmith.** An
   ICD-11 expansion lists `parent`, `child`, `source`, `browserUrl`, `blockId` and
   `codeRange` when named or under `property=*`; a client that asks for a stored property
   gets it.

## Tests

- `masked_read_of_each_property_matches_full_read` (task 188D, extended):
  - It now also asks each name of the table (SNOMED CT `module`, `parent`,
    `sufficientlyDefined`, `child`, `loinc`, `semanticTag`; elsewhere `child`, `AnswerList`,
    `RELATEDNAMES2` and map properties).
  - It compares each name its reads are reported under, including the named-only flag.
  - It covers every fixture system, as before.
  - It fails if SNOMED CT `module` is set to read only stored `module` (the task 188 bug):
    "sct-test 719259006 property=module (moduleId) None".
- `tests/property_names.rs`: the three tests named above.

## Timings

- Setup: main and branch release servers side by side on loopback, with the probe editions.
  For each request: 2 warm-ups each, then 9 runs alternating main and branch. The figure is
  the median.
- Requests:
  - SNOMED CT `<<404684003`, 1,000 rows, 4 properties
  - whole LOINC, 1,000 rows, 4 properties
  - whole RxNorm, 1,000 rows, 3 properties
  - one `$lookup` with properties on each system
- The machine had a load average of about 5 on 6 cores from other work. Medians move by up
  to 10 ms between runs of the same binary.

| request | run 1 | run 2 | run 3 | run 4 | run 5 |
|---|---|---|---|---|---|
| SNOMED CT expand (main / branch, ms) | 9.8 / 9.8 | 17.3 / 17.5 | 14.3 / 18.4 | 13.8 / 12.1 | 10.4 / 10.0 |
| LOINC expand | 18.1 / 18.5 | 17.7 / 26.9 | 29.1 / 30.9 | 18.4 / 20.5 | 19.3 / 18.2 |
| RxNorm expand | 11.6 / 11.7 | 21.0 / 20.2 | 11.4 / 11.4 | 11.5 / 11.3 | 19.1 / 12.0 |

- Lookups, runs 1-3: SNOMED CT 0.4-0.5 ms, LOINC 0.5 ms, RxNorm 2.1-2.3 ms, main and branch
  within 0.1 ms of each other.
- No consistent direction. Each response body was byte-identical between main and branch.

## Checks

- Verified by running:
  - `cargo fmt --check`
  - `cargo clippy --release --all-targets -- -D warnings`
  - `cargo test --release --locked` (538 pass)
  - `cargo test --release --locked --no-fail-fast --tests -- --ignored --skip edition::search`
    (171 pass, 0 fail; fixtures, ICD-11 and NDC editions)
  - the probe and the timings above
- Inferred, not run:
  - That the RxNorm named-only flags set after the read are the ones set during it. The
    property's member order is the same either way, and `_namedOnly` never reaches the wire.
  - That the deleted `self.props` fallback in `build_prop_filter` was dead: `props` is a
    subset of the catalog, which is checked first.
  - CPT (no table, early return) and OMOP/UNII (generic entries only) behave as before.

## Left as they are (system comparisons outside name mapping and projection)

- Filter-name spellings: LOINC `answer-list` -> `Answer`, RxNorm `tty`/`sab`/`sty`
  (edition.rs:1181). Only filters read them.
- `owns_filter` and the filters' understood lists (edition.rs, filters.rs).
- Ordering: the property ranks, LOINC parent/child sequence, expansion orders.
- Value shaping in the read: SNOMED CT parts and integer attributes, LOINC `CLASS` and
  `CLASSTYPE`, OMOP codings.
- Designation modes and ranking, flat and display paths (`catalog.rs`,
  `catalog/selection.rs`, `facts.rs` designation step).
- Versions, subsumption, maps and associations (catalog), ECL, search.
- `expand.rs`: LOINC `STATUS` as the row status. It works on facts of any source.
- The read's `All` mode gates computed properties by system (`facts.rs`
  `want_related_names` / `want_semantic_tag`).
