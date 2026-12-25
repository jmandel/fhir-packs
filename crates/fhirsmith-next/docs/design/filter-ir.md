# Filter IR: one typed filter list per compiled include (task 189, design)

Status: implemented on `task189-filter-ir` with the coordinator's decisions: split private storage in the
`filter_list` module (no raw accessor survives); `filter[j]` names the position in the compose as written; and
**no wire marker** — the section "Wire marker" below is superseded: a property `in` / `not-in` an absolute url
is read as a value set in any compose, as R6 reads an `in` value (docs/vcl.md), so `/VCL` output is unchanged. Code that
applies ordinary and then extended filters uses `Filters::split()` (a two-part destructure). The dead
`union_page_excluding_ids` mask was removed. Original design text follows.

Design status: for review. Line numbers are on `main` `b13b2f8`. They were read, not guessed, except where
"verify" is noted.

## Problem

`Clause` (src/engine/compose.rs:512-521) has `filters: Vec<Value>` (ordinary FHIR filters) and `ext_filters:
Vec<ExtFilter>` (`of` and property-in-value-set, compose.rs:316-352). About 75 reads in five files look at one of the
two lists. A site that tests `filters.is_empty()` and means "no filters" is wrong when only an extended filter is
present. Task 188 fixed three of these. There is nothing to stop a fourth.

## The type (compose.rs, next to `ExtFilter`)

```rust
pub(super) struct Filters {      // replaces Clause.filters + Clause.ext_filters; fields private
    fhir: Vec<Value>,            // ordinary filters in compose order, as the provider APIs take them (&[Value])
    fhir_index: Vec<usize>,      // their positions in compose.include[i].filter
    ext: Vec<ExtFilter>,         // `of` / property in a value set; each keeps its filter_index
}
pub(super) enum Filter<'a> { Fhir(&'a Value), Ext(&'a ExtFilter) }       // Filters::iter(), compose order
pub(super) enum FilterPlan<'a> {                                          // Filters::plan()
    Whole,                                                // no filter of any kind
    Fhir(&'a [Value]),                                    // ordinary filters only (non-empty)
    Extended { fhir: &'a [Value], ext: &'a [ExtFilter] }, // at least one extended filter; fhir may be empty
}
impl Filters {
    fn plan(&self) -> FilterPlan<'_>;
    fn fhir_only(&self) -> Option<&[Value]>; // Whole -> Some(&[]), Fhir(f) -> Some(f), Extended -> None
    fn is_empty(&self) -> bool;              // no filter of any kind
    fn len(&self) -> usize;                  // all filters (nesting's "at most one filter")
    fn ext(&self) -> &[ExtFilter];           // child value sets, upfront resolution, ext_filters_accept
    fn iter(&self) -> impl Iterator<Item = Filter<'_>>;
}
```

The rule: **the `&[Value]` that the provider APIs take can only be obtained in two ways.** One is `fhir_only()`,
which is `None` when an extended filter is present. The other is a `match` on `plan()`, which must have an
`Extended` arm and no `_ =>` arm. The variant kinds stay in `ExtFilterKind` (`Of(OfSource{All, Codes, ValueSet})`,
`PropIn{target, negated}`). `ExtFilter::child_node`'s `_ => None` (compose.rs:367-371) becomes an explicit
`Of(All | Codes(_)) => None`.

The brief lists four kinds, but there are three:
- An ordinary filter.
- `of`.
- A property `in` a value set. A filter list (`p^{f}`) is written as a nested VCL url (src/vcl.rs:1336-1338). So a
  property `in` a filter list is also `PropIn{target: Node}`.

A code list `p^{a,b}` is an ordinary FHIR `in "a,b"` (vcl.rs:1308-1310). It reads the same either way.

Why the lists are stored split and not as one `Vec<Filter>`: the providers take `&[Value]` per call, including
`matches` per code in `accepts`. A single list would need a new slice for each call or a second copy. The split is
private, `Filters::new` is the only constructor, and `iter()` gives the single list in compose order. This is open
question 1.

## Sites and what each becomes

Below, "fhir_only" means the guard binds `let Some(fhir) = c.filters.fhir_only()` in place of
`c.ext_filters.is_empty()`, and later reads in the guarded block use `fhir`. Unless a site says otherwise, the
behaviour is the same as today.

| Site (file:line) | Today | Becomes |
|---|---|---|
| compose.rs:1689-1810 `compile` loop | pushes to `filters` / `ext_filters` | pushes into a builder; `Filters::new` at the clause. Marker reading: see below |
| compose.rs:1820-1847 validation pass | `filters.iter().enumerate()` gives index among ordinary filters | same index (open question 2) |
| compose.rs:1869 UnknownFilterScope; 2000, 2011 | local vecs | local builder (`is_empty()` covers both, as today) |
| compose.rs:2028-2055 `clause` closure, listed split | two args; `listed && (either non-empty)` | one `Filters`; `listed && !filters.is_empty()` |
| compose.rs:2219 `walk_editions` | `ext_filters` child nodes | `filters.ext()` |
| compose.rs:2285, 2302, 2311, 2331, 2338 `excluded_many` | guard ext empty; then `filters.is_empty()`/`&filters` | guard `fhir_only().is_some()`; loops bind `fhir_only()` |
| compose.rs:2460 `has_filters` | either non-empty | `!filters.is_empty()` (name kept, 15 callers unchanged) |
| compose.rs:2471-2476 `whole_system` | ext empty && (fhir empty or SCT `constraint=*`) | `match plan()` |
| compose.rs:2487-2499 `ext_filters_accept` | iterates `ext_filters` | iterates `filters.ext()` |
| compose.rs:2552-2564 `accepts` | fhir `matches`, then ext, then "nothing at all" check | `match plan()` |
| expand.rs:393/400 one-include total | ext guard, `page(&only.filters)` | fhir_only |
| expand.rs:527 `excludes_closed` | `&e.filters`, ext ignored on purpose (188C) | `match plan()`, `Extended{fhir,..}` passes `fhir` with that comment |
| expand.rs:775-776 usual whole page | both empty | `is_empty()` |
| expand.rs:790-818 ext edition driver; 875; 926-930; 954-957; 963-965; 985-994 | ext seed, then fhir page/matches, ext applied after | one `match plan()` at the top of the include; arms give `fhir` and `ext` |
| expand.rs:912-918 upfront resolve | `ext_filters` | `filters.ext()` |
| expand.rs:1713, 1725, 1743, 1752, 1788, 1800, 1806 single-include page | ext guard, then `c.filters` | fhir_only |
| expand.rs:1905-1911 `plain` run; 1494 `page_union_ids` | ext in predicate, `as_slice()` | `plain` uses `fhir_only().is_some()`; collect `fhir_only()` |
| expand.rs:2299/2308 recount | ext guard, page | fhir_only |
| expand.rs:2542 CPT `walks_all` | `filters.is_empty()`, ext ignored (188C: `of` on CPT not evaluated) | `match plan()`, `Extended{fhir,..} => fhir.is_empty()` with the reason |
| expand.rs:2936, 3162 nesting | `filters.len() + ext_filters.len()` | `filters.len()` |
| expand.rs:3100 grammar notice | `filters.is_empty()`, ext ignored (188C) | `match plan()`, as CPT |
| edition_run.rs:99, 143, 259, 502 value-set-only excludes | `!e.filters.is_empty()` (no system: no ext expected) | `!e.filters.is_empty()`. Verify that an extended filter cannot appear with no system. If it can, today ignores it here and the new code takes the general path |
| edition_run.rs:202-208, 318, 379 plain run | ext guard, `as_slice()` | fhir_only |
| edition_run.rs:254, 272, 276 | ext guard, then fhir | fhir_only |
| edition_run.rs:465/472 `import_size_fast` | ext guard | fhir_only |
| edition_run.rs:530-560 `exclude_clause_bits`; 600-700 `node_predicate` | fhir predicate, then each ext ANDed | `match plan()` |
| edition_run.rs:787-804 `clause_static_closed` | ext && fhir empty => closed, else closed_fast(fhir) | `match plan()` (same four outcomes) |
| edition_run.rs:855 `is_validated_native_leaf` | ext guard | `fhir_only().is_some()` |
| edition_run.rs:918-1015 `clause_edition_ids` ext seed; 964/978 | ext seed, fhir within | `match plan()` |
| edition_run.rs:1020 general intersection; then 1034, 1053, 1067, 1094, 1111, 1120, 1193-1203 | `ext non-empty => None`, then fhir | `let Some(fhir) = fhir_only() else { return Ok(None) }` at 1020 |
| edition_run.rs:1365-1369, 1387, 1421, 1435 passthrough leaf | ext guard | fhir_only |
| intersection.rs:41, 50, 96, 128 | ext guard, `filters[0]` | fhir_only |
| validate.rs:1651-1652 `filters_run`; 1703; 1726 `clause_rejection` | fhir only (an ext-only include: "no filters run") | `match plan()`, same results; the rejection text describes `fhir` |

Not affected: src/engine/compare.rs:359-639 reads compose JSON directly (a marker is one more JSON difference
there). src/catalog/readers.rs:120 is unrelated (`share_native_filters`).

## Wire marker for the round trip

`of` already round-trips: `=` with the R6 `_op` extension is read in any compose (compose.rs:1736). What does not
round-trip is a property (not `concept`/`code`) `in` / `not-in` with a url value. vcl.rs:1339-1342 writes `p^http://vs`
and `p^{f}` (as a nested VCL url) as plain `{p, in, url}`. Outside a VCL url's compose, `compile` reads that as a code
list (compose.rs:1778, `from_vcl && is_prop_in_vs_filter`).

Proposal: vcl.rs marks those two cases, and only those (`Value::Uri`, `Value::Filters` with a non-code property), on
the value:

```json
{"property":"origin","op":"in","value":"http://example.org/vs/birds",
 "_value":{"extension":[{"url":"http://fhirsmith.org/fhir/StructureDefinition/filter-value-valueset","valueBoolean":true}]}}
```

- **Reading.** `compile` changes the condition to `(from_vcl || marked(f)) && is_prop_in_vs_filter(...)`. This
  mirrors `(from_vcl || op == "=") && is_of_filter(f)`. The predicate is the same as for a VCL url, so an inline
  `cid:` ValueSet gets exactly the answer its VCL url gets. That includes the uri-typed-property case, which stays a
  code (compose.rs:2628-2629).
- **Which inputs read differently.** Only a compose that carries this extension url on a filter's `_value`.
  - A marker on any other filter (op not `in`/`not-in`, or property `concept`/`code`) is ignored and read as today.
  - Every ValueSet without the marker is read exactly as today, including an R4/R5 `p in http://...`, which stays
    FHIRsmith's code list.
  - VCL url composes now carry the marker too. They already read it this way.
- **What else changes.** The `/VCL` body (and so its `cid:`) changes for these expressions. In
  tests/data/vcl-corpus.jsonl, 46 rows that equal FHIRsmith today will differ. They get rows in
  vcl-corpus-differs.jsonl, with the reason "marks a property in a value set". The `ours` of 89 existing differs
  rows gains the marker (counted with a script over the two files; to be confirmed by the test).
- **Url namespace.** The repo already uses `http://fhirsmith.org/fhir/StructureDefinition/expansion-trace`.
- **Ordinary extension, not modifierExtension.** A server that does not know it reads a code list, as it does
  today. This is the same trade-off `of` makes. Open question 3.

## Commit sequence (each builds, fmt/clippy clean, `cargo test --release --locked` passes)

1. compose.rs: add `Filters`, `Filter`, `FilterPlan` with the two lists inside, construct in `compile`, and keep
   temporary `pub` accessors `fhir_raw()` / `ext()` so the old reads still compile. Migrate compose.rs sites.
2. expand.rs sites.
3. edition_run.rs and intersection.rs sites.
4. validate.rs sites. Remove `fhir_raw()`, so that any raw read left fails to compile. `child_node` becomes
   exhaustive.
5. Tests: tests/vcl_expand.rs. `the_compiled_value_set_of_an_of_expression_expands_as_its_url` loses its
   `eprintln!/continue` skip. It gets a named `KNOWN_NOT_ROUND_TRIP` list (the five rows of 188C §2), and the test
   asserts that each of them still differs (red recorded). Add the same checks for `$validate-code` (each expansion
   code plus one outside the expansion) and for a `cid:` url with the ValueSet supplied as a tx-resource. Add
   fixture round-trip tests (ignored, `FHIRSMITH_EDITION_DIR`) for SNOMED/LOINC `of` and `p^{...}`.
6. vcl.rs writes the marker; regenerate vcl-corpus-differs.jsonl (scripted from the test's output); update
   src/vcl/tests.rs where pinned.
7. compose.rs reads the marker. `KNOWN_NOT_ROUND_TRIP` becomes empty, and the assertion becomes plain equality
   (green). `an_ordinary_compose_reads_of_and_in_as_fhirsmith_does` stays unchanged, plus one case: the marker on
   `concept in` is ignored.
8. docs/vcl.md, docs/not-implemented.md, AGENDA.md row 189.

Size: commits 1-4 are about +80 lines (the type) and about -20 (site guards collapse). Tests and the corpus file are
extra.

## Risks

- **Hot paths.** `plan()` / `fhir_only()` are branch-only (no allocation). `accepts` keeps one `matches` call.
- **Hidden semantic shifts in the migration.** Every site maps to an arm that reproduces its current boolean. The
  four sites where 188C ignored extended filters on purpose (`excludes_closed`, CPT `walks_all`, grammar notice,
  `filters_run`) keep that in an explicit arm with a comment. The gate corpus has no extended filters, so a slip
  there would show only in tests/vcl_expand.rs.
- **edition_run.rs:99/143/259/502:** see the table. The only possible change is toward the general path.
- **Other servers.** A client holding an old `/VCL` body (no marker) still gets the code-list reading inline.
  Expected; documented.
- **cid values.** No test outside the corpus pins a cid for these expressions; src/http/vcl.rs:178-194 pins only
  code-list cases.

## Open questions for the coordinator

1. Storage: split private vectors with an ordered `iter()` (proposed), or a literal `Vec<Filter>` plus a derived
   `Vec<Value>` copy for the provider slices?
2. The validation pass (compose.rs:1820) reports `filter[j]` with `j` counted among ordinary filters only. When an
   `of` filter comes first, the path is off by one. Fix it with `iter()` (this changes an error expression for
   mixed composes only, none in the gate), or keep it?
3. Marker: `_value` extension `http://fhirsmith.org/fhir/StructureDefinition/filter-value-valueset`
   `valueBoolean: true` (proposed). Alternatives: a `modifierExtension` (FHIR-correct for a meaning change; other
   servers would refuse with 422 rather than read codes), or a code on the R6 `_op` extension (rejected: invents an
   R6 operator code).
