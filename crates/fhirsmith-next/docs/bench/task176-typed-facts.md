# Typed facts (task 176): measured, not moved

Branch `task176-typed-facts` on `d318fa8` (task 172's jemalloc and SQLite memstatus off included).
No code change is kept: the one experiment did not pay and is reverted. This note gives the profile
the next step should start from, and what each candidate would buy.

## Profile of main with jemalloc (frame pointers, 4 CPUs, 64 connections)

`task176/runs/basefp`; shares of the server's samples. Throughput of the same binary without frame
pointers: `$validate-code` 54,100/s (67 µs CPU per call), `$lookup` 16,750/s (229 µs), cheap mix
23,780/s (159 µs); before jemalloc (task 174's branch) 38,200, 11,900 and 16,300/s.

| flood | SQLite | facts as `Value`, not SQL | of which |
|---|---|---|---|
| `$validate-code` (11 GETs) | 20.0 % | about 16 % | `read_facts_with` 4.9, fact-cache copy in `raw_lookup` 3.2, `UseValues` (a designation's `use` map copied per designation) 2.1, UCUM facts built by `Registries::lookup` 1.3, `apply_facts` 1.3, `bulk_validation_names` + `Provider::core` 1.3, `push` 0.7, `layer_rows` 0.4 |
| `$lookup` (13 GETs) | 38.3 % | about 18 % | `read_facts_with` 11.8, `lookup_designations` 2.1, `UseValues` 1.7, `push` 1.4, `edition_facts` 0.9 |

With jemalloc the `Value` share is lower than task 174 measured (allocation got cheaper): typed
facts would replace most of these 16-18 % with typed rows that still hold their strings, so the
expected gain is about half: 8-9 % on a single validation or lookup. They pass through
`read_facts_with` (SNOMED CT ranking, LOINC ordering, aliases, post-coordination: 800 lines), the
view's supplement layering (`apply_facts`, 320 lines of rules keyed on `Value` fields and the 15
underscore marks: `_lookupName`, `_baseDisplay`, `_localizedDesignation`, `_dialectDisplay`,
`_expansionDesignation`, `_designationSources`, ...) and every reader in `validate.rs`,
`expand.rs`, `compose.rs`, `lookup.rs` and `translate.rs` (43 lookup sites). That is a rewrite of
the rule code, not a change of carrier; it did not fit this round at the byte-equality bar.

## Tried and reverted

- **Applied facts kept per view** (`View::lookup` remembering, for the view it was asked of, the
  fact after supplements, so that a validation's later steps skip the cache copy, `layer_rows` and
  `apply_facts`; a copy of the view started empty). Alternated base/new, two rounds each:
  `$validate-code` 54,097 / 54,180 -> 51,117 / 52,356 a second (67.5 -> 70.5 µs CPU per call),
  `$lookup` and cheap unchanged. The answer is still handed out as an owned `Value`, so the copy
  stays, and the memo adds a key and a second copy on a miss. Reverted.

## Typed request decoding: where the time is

One client, 20 s (`task176/runs/basefp-inl`):

- `tr-inline-50000-last` (4.0 MB request, 97 ms; JS 75): reading the request into a `Value` 29 %,
  indexing the inline value set (`Catalog::index_resource`) 28 %, packing it
  (`packed::value_bytes`) 9 %, freeing the index and the tree 16 %. Decoding Parameters with the
  value set kept as raw text pays only if the index is then built from the text (a typed compose
  reader in `index_resource`); keeping the tree for the index saves nothing.
- `rep-property-100000` (4.5 MB, 78 ms; JS 79): already at JS's time with jemalloc; reading the
  request is 35 %, freeing 11 %.

## Next steps, in order of what they buy

1. `tr-inline-*`: build the inline value set's index from a borrowed typed decode of its compose
   (codes as `&str` over the request text): about 45 % of that request (parse plus frees).
2. Typed facts end to end (edition rows -> layered fact -> readers), one reader at a time behind a
   `Fact` type with a `Value` view for readers not yet moved: 8-9 % on single calls.
3. Expansion rows typed once facts are: re-measure then.
