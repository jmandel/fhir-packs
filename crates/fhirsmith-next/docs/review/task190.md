# Task 190: designation selectors and the fact read

Branch `task190-designation-selectors`. Main is the reference, last at `b1243f8`: every
answer below is the answer main gives.

## Outcome (round 2)

Narrowing the fact read to the `designation` selectors stays limited to the editions where it
is narrow by construction. The round-1 over-reads are removed.

- The test is a behaviour field set at open, not a system name:
  `Config::narrowed_designation_read`, set in `format1.rs` with the other behaviours. It is
  true where the rows leave out no stored designation for its place among the others and keep
  every text. Of the fixture editions that is LOINC: its row adds a display designation and
  does not choose one among the stored terms.
- The selector fallback in `facts.rs` reads everything unless that field is set and the
  selectors are well formed. `distinct` and `keep_designation_use` are folded into the field.
- Selectors are pushed only with no supplement in force (`catalog.rs` and
  `catalog/selection.rs`). `can_filter_designations_with_layers` is deleted.
- `expand.rs` is unchanged.
- Net source change against main: +15 / −37 lines.

The answers are main's by construction. For every edition but LOINC the read is the whole
read, as on main.

## The stored copy of the display each row leaves out (main, by behaviour)

- **preferredForLanguage editions** (ICD-11, NDC, OMOP, UNII: `keep_designation_use`). The
  expansion row (`expand.rs`, `removed_pref`) leaves out the first designation, in read order
  (item id), that is preferredForLanguage and equals the row's display. Before that it leaves
  out the localized designation equal to the display.
- **Other editions without distinct texts** (generic). The read (`facts.rs`) drops the first
  stored term, by id, equal to the trimmed display whose use is not `SY`. It then removes every
  use and adds the display designation (en-US, preferredForLanguage). The expansion row leaves
  that designation out.
- **LOINC.** The read adds the display designation and keeps every stored term (less
  RELATEDNAMES2), sorted by use. No stored copy is left out.
- **SNOMED CT.** Terms are ranked against each other by the display relations (preferred
  synonyms, dialects). The catalog asks for `Significant` or `All`, never `Selected`.
- **RxNorm (`distinctDesignationTexts`).** The read keeps the first of equal texts and then
  applies the generic rule.

## What was tried and why it was not kept

1. **A selection-independent "own copy", read alongside the selection.**
   - Rule: for each concept of the chunk, the first item by id that satisfies the rule of its
     behaviour, against the display as stored. One query: `d.text IN rarray(displays)`, the
     predicate checked in Rust.
   - The narrowed read then also took that item (`OR d.id IN rarray(copies)`). The positional
     rules downstream then meet it first, by construction.
   - Answers: identical. The per-edition suite, the synthetic tests (both behaviours) and
     byte-for-byte bodies all passed.
   - Cost: the query is a second pass over every item of the chunk's concepts. `item` has no
     index on text.
   - Same server and method as the timings below (median of 9; run 1 / run 2):

     | request | main | own-copy branch |
     |---|---|---|
     | ICD-11 MMS `es` | 29.1 / 29.4 ms | 27.2 / 26.6 ms |
     | ICD-11 MMS `indexTerm` | 32.5 / 32.2 ms | 38.9 / 37.8 ms |
     | LOINC `de-DE` | 7.1 / 7.0 ms | 11.2 / 10.4 ms |
     | NDC `en` | 3.8 / 3.9 ms | 5.5 / 5.3 ms |

     LOINC is slower than not narrowing at all: its whole read is 9.6 ms.
   - The query cannot be kept off LOINC (where no copy is left out) without telling LOINC
     from the generic rows. That again is a behaviour of the row builder, which main picks by
     system.
2. **A flag on the fact, with `removed_pref` and the generic first-equal-text rule removed.**
   - Not possible with main's answers. With `displayLanguage` the row's display is chosen
     after the read, and main leaves out a second copy equal to that display.
   - Example: ICD-11 MMS 1596449540 with `displayLanguage=es`. The display is "Peste". Main
     leaves out the Spanish title (the localized designation) and the French "Peste" (the
     first other preferredForLanguage copy). It lists the English "Plague".
   - A copy fixed at read time is decided against the stored display "Plague". It cannot name
     the French one.
   - Those reads are whole reads, so the positional rule is selection-independent there. A
     flag could only replace it for narrowed reads, leaving two mechanisms.
   - A variant of 1 that flagged an unread copy on the `Fact` instead of reading it gave the
     same answers. It needed the same second query plus a `Fact` field and an `expand.rs`
     change.
3. **Round 1: reading every preferred row, or every term equal to a display.** Correct, but
   it imitates the downstream rule by reading more than the selection. Removed.

## Claims of the first review, as found

1. **ICD-11, the display's own designation found by position: confirmed.**
   - With only the LOINC guard removed, `designation=es` dropped `{es, preferredForLanguage,
     Giardiasis}`.
   - `designation=preferredForLanguage` listed no titles: the selector SQL matches `item_use`
     rows only.
   - NDC with a supplement dropped the supplement's title.
   - Tests: `icd11_designation_selectors_read_what_the_whole_read_lists` and
     `ndc_designation_selectors_read_what_the_whole_read_lists`.
   - Now: those editions read everything, as on main.
2. **SNOMED CT with a supplement: confirmed.** Main remaps `Selected` on SNOMED CT to `All`,
   not to `Significant`. Without that remap the SNOMED CT row builder (no `Selected` mode)
   listed no native designations, and a supplement's copy of a term was reported used.
   - Fixed at the catalog: `Selected` only with no supplement in force.
   - Test: `snomed_designation_selectors_read_what_the_whole_read_lists`.
3. **"The fallback then needs only distinct texts and well-formed selectors": not so.** The
   fallback needs to know whether the rows choose a stored copy by place. That is now one
   behaviour field.

## Tests

- `tests/designation_selectors.rs` (ignored; fixtures). For each edition, `$expand` with
  `includeDesignations` and selectors is compared with the same request plus
  `urn:test:all|`. That selector matches nothing and is malformed, so it keeps the read whole.
  - Shapes: language, use (bare and `system|code`), both, a language the display is in and one
    it is not, an absent language, `urn:ietf:bcp:47|`, and preferredForLanguage; with and
    without `displayLanguage`; a listed include and a whole system; LOINC with properties.
  - Each edition is run without and with two global supplements.
  - Editions: ICD-11 MMS, ICF and Foundation; LOINC 2.83 with language packs; RxNorm; NDC;
    SNOMED CT International and Netherlands.
- `tests/omop_unii.rs` (synthetic, not ignored):
  - `designation_selectors_leave_out_the_designation_the_whole_read_leaves_out`
  - `designation_selectors_reading_only_the_later_copy_of_the_display_list_it`: French and
    English copies of the display, the French one first, selectors `en`, `fr`,
    `preferredForLanguage` and `en`+`fr`. Run for a generic edition and for a
    preferredForLanguage edition.
  - Both fail when the narrowed read omits the copy, as checked with attempt 1's copy forced
    empty. Both pass now.
- Unchanged and passing:
  - `icd11_designation_selector_keeps_the_title_equal_to_the_display`
  - `snomed_supplement_copy_of_a_term_is_not_used_with_a_designation_selector`
  - `masked_read_of_each_property_matches_full_read`
  - `loinc_masked_designations_and_properties_match_full`

## Timings (final branch)

Measured on a release build, on loopback, against one server holding ICD-11 MMS and
Foundation, LOINC 2.83 with language packs, NDC and RxNorm. Each request was a POST `$expand`
of a whole system with `count=1000`, `includeDesignations` and one `designation`. The figure
is the median of 9 warm runs. Main and branch were run alternately, twice each. Response
bodies are byte-identical once identifier and timestamp are removed, and so is ICD-11 Plague
with `displayLanguage=es`.

| request | main | branch | whole read (main, `urn:test:all|` added) |
|---|---|---|---|
| ICD-11 MMS `designation=es` | 29.1 / 29.1 ms | 28.9 / 29.4 ms | 29.6 ms |
| LOINC `designation=de-DE` | 7.1 / 7.0 ms | 6.9 / 6.4 ms | 9.6 ms |
| NDC `designation=en` | 5.1 / 3.8 ms | 3.7 / 3.9 ms | 5.5 ms |

No measurable change. Narrowing is worth about 3 ms of LOINC's 10 ms. For ICD-11 the
by-construction version cost about as much as it saved.

## Checks

- Verified by running:
  - the tests above, on main and on the branch
  - `cargo fmt --check`
  - `cargo clippy --release --all-targets -- -D warnings`
  - `cargo test --release --locked` (537 pass)
- Inferred, not run:
  - That no catalog path sends `Selected` to an edition with supplements. Both call sites now
    require `l.is_empty()`.
  - That a real OMOP or UNII file behaves like the synthetic one. They are preferredForLanguage
    editions, which read everything, as on main.
