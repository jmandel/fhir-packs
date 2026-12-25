# Property names and projection, by edition (task 191)

Inventory of main `f04c0ac`: every site that maps a property name between a request and
storage, or decides which properties a row or `$lookup` lists. Line numbers are main's.

## Terms

- **Requested name**: what `property=` (expand, lookup) or the expansion's structural needs ask
  for.
- **Stored code**: `property.code` in the edition file (link or literal rows).
- **Reported name**: the code a fact's property carries, which rows and `$lookup` list.
- **Computed**: a property no link or literal row holds (`child` as an inverse, LOINC
  `AnswerList`, SNOMED CT `loinc` / `semanticTag`, LOINC `RELATEDNAMES2` from terms, map
  properties from `mapping`).

## Name mapping sites (main)

| # | Site | Systems | What it does |
|---|---|---|---|
| N1 | `edition/facts.rs:1175-1203` `build_prop_filter` / `add_name` | SCT, LOINC, any | Requested -> stored/computed. SCT: `parent` -> `116680003`; `moduleId` and `module` -> stored `moduleId` and `module`; `sufficientlyDefined` -> `definitionStatusId`; `child`, `loinc`, `semanticTag` computed (no stored read). Others: `child` and `AnswerList` computed plus stored of that name; LOINC `RELATEDNAMES2` computed plus stored; a map property computed plus stored. Anything else: stored of that name. |
| N2 | `edition/facts.rs:1970-1985` link read | SCT | Stored -> reported: `116680003` -> `parent`, `module` -> `moduleId`, `definitionStatusId` -> `sufficientlyDefined` (value becomes a boolean). |
| N3 | `engine/lookup.rs:445-447` | SCT (any source) | `$lookup` lists `moduleId` when `module` is asked (cs-snomed.js:3554 `#askedFor(props,'module')`). |
| N4 | `edition.rs:1119-1123` `child-of` filter | SCT | The parent link is stored `116680003`, else `parent`: the same fact as N1's `parent`. |
| N5 | `edition.rs:1181-1190` filter names | LOINC, RXN | Filter `answer-list` reads stored `Answer`; RxNorm `tty`/`sab`/`sty` in any case read the upper-case stored code. Filters only; nothing else names these. |
| N6 | `edition/facts.rs:1338-1339` | LOINC, SCT | `want_related_names` / `want_semantic_tag` kept to their system (needed for `PropertyMask::All`, which wants every computed property). |

Stored-name consumers that read one stored code directly and map nothing (left as they are):
`edition/maps.rs:189` and `edition/expression/to_edition.rs:172` (`moduleId`),
`edition/ecl/meta.rs` (reference set field names), `edition/filters.rs:331` (filter validity).

## Projection sites (main)

| # | Site | Systems | What it decides |
|---|---|---|---|
| P1 | `edition/facts.rs:1205-1216` | all, LOINC | Read on every row: `status`, LOINC `STATUS`, `notSelectable`, `report=always` properties, `parent` when nesting. |
| P2 | `edition/facts.rs:2306-2316` | all | `report=named` properties are named-only (lookup lists them only when named). |
| P3 | `edition/facts.rs:1471,1977,2180` | SCT | `semanticTag`, `sufficientlyDefined` built named-only. |
| P4 | `edition/facts.rs:1950` | RXN | Every link property named-only. |
| P5 | `edition/facts.rs:1946`, `2045` | RXN | Links whose code contains `@` and the `SUPPRESS` literal are never listed. |
| P6 | `engine/lookup.rs:432-440` | NDC, ICD-11 | `$lookup` never lists NDC `kind` or ICD-11 `residual`, named or not. |
| P7 | `edition/facts.rs:455,775`, `edition/typed_bulk.rs:47-55,74,195,266` | LOINC | The status literal `STATUS`: added to validation facts, flat display rows and flat expansion rows; a non-literal `STATUS` turns the flat paths off. |
| P8 | `catalog.rs:3505-3530`, `catalog/selection.rs:1688-1712` | all | Expansion mask construction (`PropertyMask`, `definition`), written out twice, identically. |
| P9 | `engine/expand.rs:3911-3916` | all | A row lists a property when its reported code is named, `*` (not derived), or `report=always`. |
| P10 | `engine/expand.rs:3871` | LOINC | `STATUS` read as the row's status. Works on facts of any source (layers), left. |

Ordering (`facts.rs:2334` rank, LOINC parent/child sequence) and value shaping (SCT parts,
LOINC `CLASS` label, OMOP codings, SCT integer attributes) are out of scope and stay.

## Disagreements found

Checked on main against a server holding SNOMED CT International, LOINC 2.83, RxNorm, NDC and
ICD-11 MMS (`$H/task191/probe`).

1. **SNOMED CT `module`: lookup lists `moduleId`, expand lists nothing.** Intended: FHIRsmith
   does the same. `extendLookup` honours `module` (cs-snomed.js:3554), and `$expand` lists a
   provider property only when its code equals a requested name (expand.js:580-593), so
   `module` matches nothing there. The mask's read of `moduleId` for `module` is unused by
   expand; kept for lookup.
2. **NDC `kind` and ICD-11 `residual`: expand lists them, lookup never does.** Bug. FHIRsmith's
   NDC expansion properties are built by its `extendLookup` (cs-ndc.js:176
   `_propertiesFromLookup`), which never adds `kind`; ICD-11's `properties()`
   (cs-icd11.js:606) never includes `residual`. Main lists `kind` for NDC `property=kind` and
   `property=*`, and `residual` for ICD-11 `property=residual` and `property=*`. Fixed as a
   separate commit: the table hides them, so no row or lookup lists them.
3. **`module` on a SNOMED CT code system served from a CodeSystem resource (no edition).**
   Main's N3 applies to any source; FHIRsmith's resource provider lists a property only by its
   own code (cs-cs.js:1098). With the alias in the edition's table, only an edition answers
   `module`. Covered by a test.
4. **`116680003` / `definitionStatusId` requested by stored code.** Both read (the stored code
   is the default), are renamed (N2), and so match no requested name in expand or lookup:
   nothing listed. FHIRsmith knows neither name. Intended; unchanged.
5. **Mask vs read (the task 188 bug).** With N1 and N2 in one table, a name the mask reads is
   reported under the name N2 gives; the task 188D test checks each reported code.

## The table

`edition::property_names::PropertyNames` (src/edition/property_names.rs), a field of `Config`,
filled once at open in `format1.rs` from the catalog (`report` column, shapes), the file's
map properties and, where the file does not say it, the system:

- `READS` (one list, by system) and the map properties: requested name -> stored codes and
  computed properties (N1, and N4's `parent` via `stored("parent")`).
- `reported`: stored code -> reported name (N2; SNOMED CT's three).
- `lookup_aliases`: requested name -> reported name `$lookup` also accepts (N3).
- `always`: names every row reads (P1).
- `named_only`: P2 + P3 + P4 (`report = named`, SNOMED CT's two, RxNorm's links).
- `hidden`: stored codes never listed (P5, P6).
- `status`: LOINC's status literal (P7).

Consumers: `build_prop_filter` (N1, P1), the link and literal reads (N2, P5), the
named-only pass after the read (P2-P4), `$lookup` (N3; P6 is the read's `hidden`),
`child-of` (N4), the LOINC status sites (P7). P8 is one `View::expansion_mask`.
`PropFilter`'s six `want_*` flags are one `computed` list.

A table, not a trait: every case is a name, a list of names or a flag. The value shaping
that goes with a name (SNOMED CT `definitionStatusId` read as a boolean, parts) stays in the
read beside its SQL.

Left as they are: N5 (filter-name spellings, read by filters only), N6 (the read's `All`
mode gates computed properties by system), P9 (expand.rs matches reported names, which is
FHIRsmith's rule), P10 (works on facts of any source, not only editions).
