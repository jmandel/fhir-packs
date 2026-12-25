# System-name checks

Every non-test line in `src/` that compares a code system URL with a known system
(`SCT`, `LOINC`, `RXN`, `OMOP`, `CPT`, `UNII`, `NDC`, `ICF`, ICD-11 `http://id.who.int/...`,
or the literal URLs), as listed at commit cb0197a by a pattern search (354 lines). Each line
is classed by what it decides:

- capability: a property of that code system or its edition data (grammar, post-coordination,
  file layout, a provider only it has).
- parity: done because FHIRsmith does it (its orders, messages, which properties it emits),
  not because FHIR or the code system asks for it.
- dead: has no effect on any answer.
- test-only: in a `#[cfg(test)]` measurement module.
- other: performance gates limited to named systems, mixed or unclear cases.

The group column names the question a check asks; checks with the same group ask the same
question. "Now" says what became of the line.

Task 204b (format round 2) removed the system fallbacks this list records as converted: a
file without `behaviour.grammar` has plain codes, a file without `linkOrder` or
`searchTieBreak` has their defaults, the FHIRsmith expansion orders come from
`behaviour.expansionOrder`, and the CPT, NDC, ICD-11 and RxNorm reporting, expansion-limit,
copyright and VCL lines are catalog or behaviour data (FORMAT-COMPAT.md). The line numbers
below are from cb0197a.

## Summary

| Class | Lines | Converted | Removed | Remain |
|---|---:|---:|---:|---:|
| capability | 117 | 24 | 18 | 75 |
| parity | 186 | 22 | 1 | 163 |
| dead | 4 | 1 | 3 | 0 |
| test-only | 6 | 0 | 0 | 6 |
| other | 41 | 1 | 0 | 40 |
| total | 354 | 48 | 22 | 284 |

Converted:

- 16 lines asking whether the SNOMED CT grammar applies (expressions, ECL, normal forms) read
  `Config::snomed_grammar`, resolved at load from `behaviour.grammar` (fallback: the system,
  for files without the key) in `format1::snomed_grammar`. One of them had been classed dead
  (`edition.rs:1871`); it is converted like the others.
- 10 ordering lines tied to FHIRsmith's expansion order read the edition's resolved
  `Config::js_order`, `Config::link_order` or `Config::search_tie_break`; their system
  fallbacks moved into `edition::order::js_order` and `edition::order::link_and_search_order`
  (the 6 new system comparisons in `src/edition/order.rs`, and 1 in `format1::snomed_grammar`,
  are these fallbacks).

- 13 lines restricting RxNorm selections to its live concepts (`rxnorm-live`: the concepts
  in RXNCONSO, with a SUPPRESS row) read `Config::domain`, the file's `behaviour.domain`
  (task 205; the RxNorm importer writes `"SUPPRESS"`), through `Edition::domain_ids` /
  `within_domain`; the post-page-full fast path asks `EditionIdentity::domain`.

Removed: three dead checks (see the table).

CPT (task 203): FHIRsmith's CPT database is converted to `tx-terminology/1` by `tx-import
convert cpt` and read by the ordinary reader; the separate reader (`src/edition/cpt.rs`) and its
table-name detection are gone, and `Edition::t1` is no longer optional (the two `t1.is_none()`
checks in `ecl/refine.rs` went with it). Of the 30 CPT lines in the table, 14 existed because
the old reader had no concept ids and are removed, one (`owns_filter`) is answered by the
file's `behaviour.filters`, 9 ask whether the CPT grammar applies and read
`Config::cpt_grammar` (`behaviour.grammar` = `cpt`), 5 are FHIRsmith's CPT provider's
presentation: since task 203b the converted file holds that presentation (definition rows,
`behaviour.preferredForLanguage`, each designation's type as an item literal) and 4 of them
are removed; the fifth (VCL `of` not offered, with UNII) remains a system comparison. One
system comparison was added: `modifier` is filter-only for CPT (`property_names.rs`, beside
NDC `kind`). The `$lookup` notice stays. Not in the table and kept as
parity: the 1,000-code expansion cap (`expand.rs` `cpt_clause`, `cpt_walk`, its message,
`edition_run.rs:863`) and the refusal of a text filter on a whole or filtered CPT include.

Not converted, and why:

- Most parity lines are the answers this server gives because FHIRsmith gives them (its
  orders, message texts, emitted properties, search semantics). They have no specification
  alternative written down, so they are not switches in `crate::parity`; changing them would
  need new behaviour, not a branch.
- Capability groups that recur but have no per-edition value yet: `language-refsets` (14, `catalog.language`),
  `understood-filters` / `owns-filter` (13, `config.filter_rules`), `icf-qualifiers`,
  `implicit-valuesets`. Candidates for the same treatment as
  `snomed_grammar`; each needs checking that the edition value and the system agree for
  every installed edition before switching.
- One-off checks are left alone.
- `other` is mostly `named-fast-path`: performance paths offered only to SNOMED CT, LOINC
  and RxNorm. Opening them to any edition is a performance change, not a refactor.

## Lines

Site is file:line at cb0197a.

| Site | Function | Decides | Class | Group | Now |
|---|---|---|---|---|---|
| src/catalog.rs:67 | costly_filter | SNOMED CT ECL constraint filter counted as costly (whole-set evaluation) | capability | has-ecl | remains at src/catalog.rs:67 |
| src/catalog.rs:851 | version_matches | SNOMED version given as edition URI matches edition/version/date versions | capability | sct-version-uri | remains at src/catalog.rs:851 |
| src/catalog.rs:992 | lazy_supplements_for | supplements targeting a SNOMED edition URI apply to that edition's versions | capability | sct-version-uri | remains at src/catalog.rs:992 |
| src/catalog.rs:1558 | source | SNOMED version without /version/ picks latest installed version of that edition | capability | sct-version-uri | remains at src/catalog.rs:1558 |
| src/catalog.rs:1878 | subsumption | RxNorm $subsumes always answers not-subsumed for different codes | capability | no-hierarchy | remains at src/catalog.rs:1881 |
| src/catalog.rs:1893 | subsumption | ICF: strip qualifier suffix (.x / +x) before hierarchy test | capability | icf-qualifiers | remains at src/catalog.rs:1905 |
| src/catalog.rs:1928 | closure_relations | RxNorm $closure: no relations (every pair not-subsumed) | capability | no-hierarchy | remains at src/catalog.rs:1940 |
| src/catalog.rs:1940 | closure_relations | ICF/HGVS excluded from ancestor-walk closure; fall back to pairwise subsumption | capability | icf-qualifiers | remains at src/catalog.rs:1952 |
| src/catalog.rs:2036 | closure_displays | LOINC in non-English languages: read facts instead of stored English displays | capability | loinc-language-display | remains at src/catalog.rs:2052 |
| src/catalog.rs:2169 | rows_never_nest | RxNorm expansion rows never nested (no parent property) | capability | no-hierarchy | remains at src/catalog.rs:2185 |
| src/catalog.rs:2505 | text_language | SNOMED text search language = edition default language if it has descriptions | parity | search-language | remains at src/catalog.rs:2521 |
| src/catalog.rs:2548 | text_search_languages | RxNorm names searched in English whatever request language; supplements in own | parity | search-language | remains at src/catalog.rs:2564 |
| src/catalog.rs:2554 | text_search_languages | SNOMED search language ignores supplement languages (edition languages only) | parity | search-language | remains at src/catalog.rs:2570 |
| src/catalog.rs:2788 | lookup_kept | SNOMED $lookup normalForm / normalFormTerse properties computed | capability | has-normal-form | remains at src/catalog.rs:2804 |
| src/catalog.rs:2962 | unspecialized_lookup | ICF: look up qualified code via its base concept | capability | icf-qualifiers | remains at src/catalog.rs:2978 |
| src/catalog.rs:2980 | invalid_code_reason | CPT: invalid-code reason from CPT modifier rules | capability | cpt-provider | converted: `config.cpt_grammar` at src/catalog.rs:3003 |
| src/catalog.rs:2987 | invalid_code_reason | SNOMED non-numeric code: report FHIRsmith expression parser's error text | parity | has-postcoordination | remains at src/catalog.rs:3003 |
| src/catalog.rs:2993 | invalid_code_reason | SNOMED expression: reason from expression validation against edition | capability | has-postcoordination | remains at src/catalog.rs:3009 |
| src/catalog.rs:2999 | invalid_code_reason | ICF: reason from ICF qualifier validation | capability | icf-qualifiers | remains at src/catalog.rs:3015 |
| src/catalog.rs:3056 | listed_ordinals | cached ordinal index for include concept lists only for SCT/LOINC/RxNorm editions | other | named-fast-path | remains at src/catalog.rs:3076 |
| src/catalog.rs:3115 | listed_ordinals | SNOMED expression in concept list disables ordinal index | capability | has-postcoordination | remains at src/catalog.rs:3135 |
| src/catalog.rs:3243 | probe_codes | ICF: qualified code counts as known code | capability | icf-qualifiers | remains at src/catalog.rs:3263 |
| src/catalog.rs:3340 | mapped_expansion_displays | flat display fast path only for SCT/LOINC/RxNorm editions | other | named-fast-path | remains at src/catalog.rs:3360 |
| src/catalog.rs:3373 | flat_rows | flat code/display/status rows only for SCT/LOINC/RxNorm editions | other | named-fast-path | remains at src/catalog.rs:3393 |
| src/catalog.rs:3417 | status_facts | non-named systems read status from resource fact in place | other | named-fast-path | remains at src/catalog.rs:3437 |
| src/catalog.rs:3451 | with_rxnorm_status | RxNorm inactive rows: recompute status (SUPPRESS/obsolete) as expansion lists it | parity | rxnorm-status | remains at src/catalog.rs:3471 |
| src/catalog.rs:3495 | expansion_mask | SNOMED default English: list only dialect designations | parity | language-refsets | remains at src/catalog.rs:3515 |
| src/catalog.rs:3511 | expansion_mask | SNOMED with designations: list only significant designations | parity | language-refsets | remains at src/catalog.rs:3531 |
| src/catalog.rs:3572 | expansion_facts_masked | display-language flat rows via expansion_displays only for SCT/LOINC | other | named-fast-path | remains at src/catalog.rs:3592 |
| src/catalog.rs:3657 | lean_resource_rows | lean resource rows refused for SCT/LOINC/RxNorm URLs | other | named-fast-path | remains at src/catalog.rs:3677 |
| src/catalog.rs:3931 | version_key | RxNorm MMDDYYYY versions sorted as YYYYMMDD | capability | version-ordering | remains at src/catalog.rs:3951 |
| src/catalog/associations.rs:18 | implicit_translate | only SNOMED URLs (bare or edition) carry ?fhir_cm= association maps | capability | sct-implicit-maps | remains at src/catalog/associations.rs:18 |
| src/catalog/associations.rs:27 | implicit_translate | association map: source coding of another system gives no rows | capability | sct-implicit-maps | remains at src/catalog/associations.rs:27 |
| src/catalog/associations.rs:28 | implicit_translate | association map: target system other than SNOMED gives no rows | capability | sct-implicit-maps | remains at src/catalog/associations.rs:28 |
| src/catalog/associations.rs:34 | implicit_translate | edition URI in map URL restricts the SNOMED version used | capability | sct-version-uri | remains at src/catalog/associations.rs:34 |
| src/catalog/edition_maps.rs:120 | identifier_maps | SNOMED->other identifier-scheme maps (source side SNOMED) | capability | sct-identifier-maps | remains at src/catalog/edition_maps.rs:120 |
| src/catalog/edition_maps.rs:121 | identifier_maps | other->SNOMED identifier-scheme maps (target side SNOMED) | capability | sct-identifier-maps | remains at src/catalog/edition_maps.rs:121 |
| src/catalog/edition_maps.rs:202 | edition_translation_maps | edition-to-edition maps only between two SNOMED editions | parity | sct-edition-translation | remains at src/catalog/edition_maps.rs:202 |
| src/catalog/edition_maps.rs:289 | identifier_map_by_url | bare SCT URL with ?fhir_cm=<module> is not a module identifier map | capability | sct-version-uri | remains at src/catalog/edition_maps.rs:289 |
| src/catalog/edition_maps.rs:297 | identifier_map_by_url | candidate editions for module map: SNOMED editions only | capability | sct-identifier-maps | remains at src/catalog/edition_maps.rs:297 |
| src/catalog/edition_maps.rs:322 | edition_map_translations | edition translation map: only SNOMED codes translate | parity | sct-edition-translation | remains at src/catalog/edition_maps.rs:322 |
| src/catalog/load.rs:216 | warm_package_stores | warm RxNorm name postings on a background thread | other | rxnorm-name-postings | remains at src/catalog/load.rs:216 |
| src/catalog/load.rs:449 | load_editions | SNOMED resource without name gets FHIRsmith provider name "SCT <edition>" | parity | resource-metadata | remains at src/catalog/load.rs:449 |
| src/catalog/load.rs:487 | load_editions | SNOMED edition resource gets web-source extension | parity | resource-metadata | remains at src/catalog/load.rs:487 |
| src/catalog/load.rs:491 | load_editions | LOINC edition gets per-language search-name cache (file path) | other | loinc-search-names | remains at src/catalog/load.rs:491 |
| src/catalog/selection.rs:105 | split_filters | SNOMED display-regex filter: compute the edition search language | parity | search-language | remains at src/catalog/selection.rs:105 |
| src/catalog/selection.rs:141 | split_filters | SNOMED display-regex filter tagged with _language to search | parity | search-language | remains at src/catalog/selection.rs:141 |
| src/catalog/selection.rs:193 | probe_candidates | SNOMED is-a filter on listed codes: edition hierarchy_candidates fast path | other | named-fast-path | remains at src/catalog/selection.rs:193 |
| src/catalog/selection.rs:227 | candidate_order | native edition: only SNOMED advertises open candidate order for is-a filters | other | named-fast-path | remains at src/catalog/selection.rs:227 |
| src/catalog/selection.rs:230 | candidate_order | resource-backed ICF/SCT excluded from traversal candidate order | capability | icf-qualifiers | remains at src/catalog/selection.rs:230 |
| src/catalog/selection.rs:384 | resource_match | ICF qualified / qualifier filters evaluated on code stem | capability | icf-qualifiers | remains at src/catalog/selection.rs:384 |
| src/catalog/selection.rs:864 | page_untraced | supplement-only not-in/exists=false refused except for SNOMED | parity | supplement-filters | remains at src/catalog/selection.rs:864 |
| src/catalog/selection.rs:996 | page_untraced | ICF/HGVS/M49/procedural resources not fact-free selections | capability | icf-qualifiers | remains at src/catalog/selection.rs:996 |
| src/catalog/selection.rs:1099 | page_untraced | whole ICF resource listing not closed | capability | icf-qualifiers | remains at src/catalog/selection.rs:1094 |
| src/catalog/selection.rs:1130 | page_untraced | active-only whole ICF or SNOMED resource listing not closed | capability | has-postcoordination | remains at src/catalog/selection.rs:1125 |
| src/catalog/selection.rs:1150 | page_untraced | ICF excluded from hierarchy-driven candidate selection | capability | icf-qualifiers | remains at src/catalog/selection.rs:1145 |
| src/catalog/selection.rs:1164 | page_untraced | ICF excluded from code=/in operand resolution | capability | icf-qualifiers | remains at src/catalog/selection.rs:1156 |
| src/catalog/selection.rs:1195 | page_untraced | ICF/M49 excluded from property-value prefilter | capability | icf-qualifiers | remains at src/catalog/selection.rs:1187 |
| src/catalog/selection.rs:1364 | page_untraced | resource page closed? never for ICF | capability | icf-qualifiers | remains at src/catalog/selection.rs:1356 |
| src/catalog/selection.rs:1365 | page_untraced | resource SNOMED page with no native filters not closed | capability | has-postcoordination | remains at src/catalog/selection.rs:1357 |
| src/catalog/selection.rs:1380 | native_edition_identity | CPT editions excluded from Id set algebra | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/catalog/selection.rs:1630 | mapped_expansion_codes_and_displays | flat code/display by ids only for SCT/LOINC/RxNorm editions | other | named-fast-path | remains at src/catalog/selection.rs:1622 |
| src/catalog/selection.rs:1684 | expansion_facts_masked_by_ids | flat rows by ids only for SCT/LOINC/RxNorm | other | named-fast-path | remains at src/catalog/selection.rs:1676 |
| src/catalog/selection.rs:1707 | expansion_facts_masked_by_ids | flat display-language rows only for SCT/LOINC | other | named-fast-path | remains at src/catalog/selection.rs:1699 |
| src/catalog/selection.rs:2339 | eval_prop_in_supplement | RxNorm supplement-property selection keeps only live (non-suppressed) concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/catalog/selection.rs:2473 | edition_selection_closed | CPT selection open unless filtered without modified=true | capability | cpt-modifiers | converted: `config.cpt_grammar` at src/catalog/selection.rs:2466 |
| src/catalog/selection.rs:2489 | without_expressions | SNOMED selection open unless expressions=false filter | capability | has-postcoordination | remains at src/catalog/selection.rs:2481 |
| src/catalog/supplements.rs:65 | layers | supplement targeting a SNOMED edition URI applies to that edition's versions | capability | sct-version-uri | remains at src/catalog/supplements.rs:65 |
| src/edition.rs:785 | subsumption | CPT $subsumes: known codes (incl. modifier codes) are equivalent or not-subsumed | capability | cpt-provider | converted: `config.cpt_grammar` at src/edition.rs:792 |
| src/edition.rs:964 | target_ids | LOINC link filter value may be a part name (case-insensitive display match) | parity | loinc-part-by-name | remains at src/edition.rs:969 |
| src/edition.rs:993 | filter | OMOP filters handled by the OMOP-specific evaluator | capability | omop-provider | remains at src/edition.rs:998 |
| src/edition.rs:996 | filter | RxNorm RB/RN/RO: REL filter as union of its RELA members, CUI: prefix stripped | capability | rxnorm-rel-union | remains at src/edition.rs:1001 |
| src/edition.rs:1028 | filter | LOINC copyright = LOINC\|3rdParty filter from Copyright posting | capability | loinc-copyright | remains at src/edition.rs:1033 |
| src/edition.rs:1040 | filter | LOINC child / AnswerList filters evaluated as inverse relationships | capability | inverse-filter | remains at src/edition.rs:1045 |
| src/edition.rs:1043 | filter | SNOMED mapped:<scheme> exists filter over alternate identifiers | parity | sct-identifier-maps | remains at src/edition.rs:1048 |
| src/edition.rs:1068 | filter | SNOMED display regex matched over descriptions in search language | parity | display-regex | remains at src/edition.rs:1073 |
| src/edition.rs:1076 | filter | LOINC CLASSTYPE regex matched against class names, not codes | parity | loinc-classtype-labels | remains at src/edition.rs:1081 |
| src/edition.rs:1095 | filter | SNOMED constraint = <ECL> evaluated by ECL engine | capability | has-ecl | converted: `config.snomed_grammar` |
| src/edition.rs:1105 | filter | LOINC ancestor filter uses descendant closure | capability | loinc-ancestor-filter | remains at src/edition.rs:1110 |
| src/edition.rs:1107 | filter | SNOMED in/not-in list splitting drops empty items | parity | sct-in-list-parsing | remains at src/edition.rs:1112 |
| src/edition.rs:1135 | filter | SNOMED generalizes excludes the concept itself | parity | generalizes-self | remains at src/edition.rs:1140 |
| src/edition.rs:1148 | filter | SNOMED concept in <refset>: members of the reference set | capability | has-refsets | remains at src/edition.rs:1153 |
| src/edition.rs:1158 | filter | SNOMED concept in unknown concept: error "The SNOMED CT Concept X is not known" | parity | has-refsets | remains at src/edition.rs:1163 |
| src/edition.rs:1174 | filter | LOINC answers-for in: union of = per value | parity | loinc-answer-lists | remains at src/edition.rs:1179 |
| src/edition.rs:1204 | filter | RxNorm TTY/SAB/STY property names accepted in any case | parity | case-insensitive-props | remains at src/edition.rs:1209 |
| src/edition.rs:1209 | filter | LOINC relationship type with no rows in release selects nothing | parity | loinc-relationships | remains at src/edition.rs:1214 |
| src/edition.rs:1252 | filter | LOINC CLASSTYPE filter value given as label mapped to code | parity | loinc-classtype-labels | remains at src/edition.rs:1257 |
| src/edition.rs:1257 | filter | LOINC ORDER_OBS value matched case-insensitively | parity | case-insensitive-values | remains at src/edition.rs:1262 |
| src/edition.rs:1265 | filter | LOINC STATUS=NotStated also selects concepts without STATUS | parity | loinc-status-notstated | remains at src/edition.rs:1270 |
| src/edition.rs:1271 | filter | literal filter values matched case-insensitively for LOINC/RxNorm/SNOMED | parity | case-insensitive-values | remains at src/edition.rs:1276 |
| src/edition.rs:1288 | expressions_filter | SNOMED expressions = filter (include/exclude postcoordinated) | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition.rs:1295 | check_filters | ICD-11 URL: filter acceptance by cs-icd11.js doesFilter | parity | understood-filters | remains at src/edition.rs:1300 |
| src/edition.rs:1297 | check_filters | only named systems (or behaviour.filters) get unknown-filter errors | parity | understood-filters | remains at src/edition.rs:1302 |
| src/edition.rs:1309 | check_filters | OMOP filter acceptance by omop_understands | parity | understood-filters | remains at src/edition.rs:1314 |
| src/edition.rs:1311 | check_filters | UNII understands no filter | parity | understood-filters | remains at src/edition.rs:1316 |
| src/edition.rs:1312 | check_filters | SNOMED filter acceptance by snomed_understands | parity | understood-filters | remains at src/edition.rs:1317 |
| src/edition.rs:1313 | check_filters | RxNorm filter acceptance by rxnorm_understands | parity | understood-filters | remains at src/edition.rs:1318 |
| src/edition.rs:1352 | owns_filter | CPT owns kind/modifier/modified filters (supplements not consulted) | parity | owns-filter | removed (`behaviour.filters` of the CPT file) |
| src/edition.rs:1355 | owns_filter | OMOP owns only domain filter | parity | owns-filter | remains at src/edition.rs:1360 |
| src/edition.rs:1358 | owns_filter | UNII owns no filter | parity | owns-filter | remains at src/edition.rs:1363 |
| src/edition.rs:1363 | owns_filter | SNOMED owns moduleId/constraint/expressions | parity | owns-filter | remains at src/edition.rs:1368 |
| src/edition.rs:1364 | owns_filter | LOINC owns LIST/answers-for/answer-list/ancestor/child/AnswerList/copyright | parity | owns-filter | remains at src/edition.rs:1369 |
| src/edition.rs:1375 | owns_filter | RxNorm owns SAB/TTY/STY/RB/RN/RO (any case) | parity | owns-filter | remains at src/edition.rs:1380 |
| src/edition.rs:1522 | probe_codes | CPT codes resolved via cpt_bulk (modifier codes) | capability | cpt-provider | converted: `config.cpt_grammar` at src/edition.rs:1567 (expressions only) |
| src/edition.rs:1544 | probe_codes | SNOMED expression codes resolved to their normal-form code | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition.rs:1568 | absent_codes | CPT codes not decided by one concept-table statement | capability | cpt-provider | converted: `config.cpt_grammar` at src/edition.rs:1580 |
| src/edition.rs:1569 | absent_codes | SNOMED expressions force per-code probing | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition.rs:1642 | filter_codes_of | CPT filter membership via cpt::accepts on computed facts | capability | cpt-provider | converted: `config.cpt_grammar` at src/edition.rs:1696 |
| src/edition.rs:1658 | filter_codes_of | RxNorm selections exclude archived (non-live) concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition.rs:1663 | filter_codes_of | whole SNOMED selection limited to active concepts | parity | sct-whole-active-only | remains at src/edition.rs:1668 |
| src/edition.rs:1741 | listed_text_hits | SNOMED text filter over listed codes via SNOMED description search | parity | text-search-impl | remains at src/edition.rs:1746 |
| src/edition.rs:1749 | listed_text_hits | CPT text filter over computed CPT facts | capability | cpt-provider | removed (task 203b: the file holds what cs-cpt.js presents) |
| src/edition.rs:1757 | listed_text_hits | RxNorm few-codes text search via RxNorm name postings | parity | text-search-impl | remains at src/edition.rs:1762 |
| src/edition.rs:1762 | listed_text_hits | non-RxNorm few-codes generic text search | parity | text-search-impl | remains at src/edition.rs:1767 |
| src/edition.rs:1787 | listed_text_hits | RxNorm listed text search via RxNorm postings | parity | text-search-impl | remains at src/edition.rs:1792 |
| src/edition.rs:1818 | sql_matches_native | CPT membership via cpt::accepts | capability | cpt-provider | converted: `config.cpt_grammar` at src/edition.rs:1826 |
| src/edition.rs:1824 | sql_matches_native | SNOMED expression membership | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition.rs:1859 | matches_native_many | CPT skips concept-id batch resolution | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition.rs:1871 | matches_native_many | SNOMED: a resolved concept id that is an expression goes slow path | dead | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition.rs:1892 | matches_id | SNOMED ECL * filter skipped for a resolved concept | capability | has-ecl | converted: `config.snomed_grammar` |
| src/edition.rs:2014 | selection_ids | CPT has no id selection | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition.rs:2039 | id_filter | CPT has no id filter | capability | cpt-provider | converted: `config.cpt_grammar` at src/edition.rs:2045 |
| src/edition.rs:2049 | id_filter | RxNorm id filter restricted to live concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition.rs:2054 | id_filter | whole SNOMED id filter active only | parity | sct-whole-active-only | remains at src/edition.rs:2059 |
| src/edition.rs:2116 | broad_hierarchy_page_kept | broad hierarchy page cut from stored closure only for SNOMED | other | named-fast-path | remains at src/edition.rs:2121 |
| src/edition.rs:2347 | usual_whole_ids | FHIRsmith whole-system hierarchy walk only for SNOMED/LOINC | parity | js-hierarchy-walk | converted: `config.js_order.whole_walk` |
| src/edition.rs:2353 | usual_whole_ids | whole SNOMED walk counts only active concepts | parity | sct-whole-active-only | remains at src/edition.rs:2359 |
| src/edition.rs:2397 | walk_from_roots | SNOMED walk roots = active concepts without parent; others every concept | parity | js-hierarchy-walk | remains at src/edition.rs:2403 |
| src/edition.rs:2471 | id_map | no id map for CPT editions | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition.rs:2597 | page_ids_within | RxNorm page restricted to live concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition.rs:2611 | page_ids_within | RxNorm listed in code-string order under fhirsmith order | parity | rank-order | converted: `config.js_order.code_text` |
| src/edition.rs:2614 | page_ids_within | SNOMED selections sorted by stored rank under fhirsmith order | parity | rank-order | converted: `config.js_order.concept_rank` |
| src/edition.rs:2615 | page_ids_within | LOINC always sorted by rank even above 4096 | parity | rank-order | remains at src/edition.rs:2620 |
| src/edition.rs:2713 | sql_page_in_language | CPT page built from computed codes | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition.rs:2753 | sql_page_ids_ordered | SNOMED single hierarchy filter: page from stored closure ranges | other | named-fast-path | remains at src/edition.rs:2758 |
| src/edition.rs:2778 | sql_page_ids_ordered | SNOMED ECL * (all, not active-only): stored id order | parity | rank-order | remains at src/edition.rs:2783 |
| src/edition.rs:2795 | sql_page_ids_ordered | SNOMED ECL * : stored walk order | parity | rank-order | remains at src/edition.rs:2800 |
| src/edition.rs:2816 | sql_page_ids_ordered | RxNorm whole selection in code-string order | parity | rank-order | converted: `config.js_order.code_text` |
| src/edition.rs:2817 | sql_page_ids_ordered | whole RxNorm page from live-concept posting ranges | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition.rs:2862 | sql_page_ids_ordered | active-only walk: SNOMED uses walk (active prefix), others active order | capability | walk-layout | remains at src/edition.rs:2867 |
| src/edition.rs:2879 | sql_page_ids_ordered | whole active-only SNOMED reads walk slice | dead | walk-layout | removed (dead) |
| src/edition.rs:2894 | sql_page_ids_ordered | SNOMED ECL * with text treated as unrestricted text search | capability | has-ecl | converted: `config.snomed_grammar` |
| src/edition.rs:2999 | sql_page_ids_ordered | RxNorm filtered selection limited to live concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition.rs:3005 | sql_page_ids_ordered | RxNorm unfiltered selection = live posting | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition.rs:3034 | sql_page_ids_ordered | SNOMED single is-a/ECL filter: root first, ECL own order | parity | rank-order | remains at src/edition.rs:3025 |
| src/edition.rs:3056 | sql_page_ids_ordered | SNOMED selections always sorted by rank under fhirsmith order | parity | rank-order | converted: `config.js_order.concept_rank` |
| src/edition.rs:3059 | sql_page_ids_ordered | trace note text for ordering choice | other | rank-order | remains at src/edition.rs:3050 |
| src/edition.rs:3066 | sql_page_ids_ordered | LOINC exempt from stored-order shortcut above 4096 | parity | rank-order | remains at src/edition.rs:3057 |
| src/edition/closure.rs:34 | closure_relations | CPT editions get no batched $closure relations | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/derived_probe.rs:55 | probe | SNOMED: active-only name-language scan in a timing probe | test-only | derived-probe | remains at src/edition/derived_probe.rs:55 |
| src/edition/derived_probe.rs:74 | probe | RxNorm code-sort timing row | test-only | derived-probe | remains at src/edition/derived_probe.rs:74 |
| src/edition/derived_probe.rs:89 | probe | SNOMED/LOINC whole-walk timing row | test-only | derived-probe | remains at src/edition/derived_probe.rs:89 |
| src/edition/derived_probe.rs:104 | probe | RxNorm postings/live timing rows | test-only | derived-probe | remains at src/edition/derived_probe.rs:104 |
| src/edition/derived_probe.rs:134 | probe | LOINC search-names timing rows | test-only | derived-probe | remains at src/edition/derived_probe.rs:134 |
| src/edition/derived_probe.rs:190 | probe | SNOMED identifier-modules / folded-names timing rows | test-only | derived-probe | remains at src/edition/derived_probe.rs:190 |
| src/edition/excluding.rs:103 | union_page_excluding | CPT: no set-based include/exclude page | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/excluding.rs:247 | kept_exclude_filters | SNOMED ECL * exclude filter holds every concept | capability | has-ecl | converted: `config.snomed_grammar` |
| src/edition/excluding.rs:272 | exclusion | CPT: no exclusion set | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/expression/to_edition.rs:135 | edition_dependency | edition dependency only for SNOMED editions | dead | sct-edition-translation | removed (dead) |
| src/edition/facts.rs:158 | batch_normal_forms | normalForm/normalFormTerse computed only for SNOMED | capability | has-normal-form | converted: `config.snomed_grammar` |
| src/edition/facts.rs:370 | lookup_designations | SNOMED $lookup designations ordered by description id within rank | parity | designation-order | remains at src/edition/facts.rs:371 |
| src/edition/facts.rs:407 | lookup_designations | SNOMED designation order key = external (description) id | parity | designation-order | remains at src/edition/facts.rs:408 |
| src/edition/facts.rs:450 | display_terms | validation display terms ranked/tagged by language refsets only for SNOMED | parity | language-refsets | remains at src/edition/facts.rs:451 |
| src/edition/facts.rs:519 | bulk_validation_codes | CPT validation facts from cpt_bulk | capability | cpt-provider | removed (task 203b: the file holds what cs-cpt.js presents) |
| src/edition/facts.rs:543 | bulk_validation_codes | SNOMED expression codes get full facts in validation | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition/facts.rs:573 | preferred_synonyms | preferred synonyms by language refset only for SNOMED with language relations | capability | language-refsets | remains at src/edition/facts.rs:574 |
| src/edition/facts.rs:617 | preferred_synonyms_of_items | same as preferred_synonyms for given items | capability | language-refsets | remains at src/edition/facts.rs:618 |
| src/edition/facts.rs:772 | prepare_common | pre-prepare common statements only for SNOMED/LOINC readers | other | named-fast-path | remains at src/edition/facts.rs:773 |
| src/edition/facts.rs:814 | bulk_without_properties | property-less expansion facts fast path only for SNOMED/LOINC | other | named-fast-path | remains at src/edition/facts.rs:815 |
| src/edition/facts.rs:852 | expansion_displays | display-language expansion displays fast path only for SNOMED/LOINC | other | named-fast-path | remains at src/edition/facts.rs:853 |
| src/edition/facts.rs:863 | expansion_displays | SNOMED with language relations: English answered by dialect display | capability | language-refsets | remains at src/edition/facts.rs:864 |
| src/edition/facts.rs:865 | expansion_displays | LOINC with no preferred use: display designation answers en/en-US | parity | loinc-display-designation | remains at src/edition/facts.rs:866 |
| src/edition/facts.rs:899 | expansion_displays | LOINC rows get a display designation first | parity | loinc-display-designation | remains at src/edition/facts.rs:900 |
| src/edition/facts.rs:962 | expansion_displays | SNOMED designations ordered by rank, others by id | parity | designation-order | remains at src/edition/facts.rs:963 |
| src/edition/facts.rs:970 | expansion_displays | LOINC reads only names its search-name lists keep | other | loinc-search-names | remains at src/edition/facts.rs:971 |
| src/edition/facts.rs:1033 | expansion_displays | LOINC RELATEDNAMES2 items are not row designations | capability | loinc-related-names | remains at src/edition/facts.rs:1034 |
| src/edition/facts.rs:1043 | expansion_displays | SNOMED designations ranked with preferred refsets | parity | designation-order | remains at src/edition/facts.rs:1044 |
| src/edition/facts.rs:1065 | expansion_displays | SNOMED designations in lookup order; LOINC display first then sorted | parity | designation-order | remains at src/edition/facts.rs:1066 |
| src/edition/facts.rs:1101 | bulk_without_named_links | RxNorm $lookup without properties omits links | parity | named-only-links | remains at src/edition/facts.rs:1102 |
| src/edition/facts.rs:1120 | facts_masked_by_ids | CPT facts not read by ids | capability | cpt-provider | removed (task 203b: the file holds what cs-cpt.js presents) |
| src/edition/facts.rs:1239 | read_facts_masked | CPT facts from cpt_bulk | capability | cpt-provider | removed (task 203b: the file holds what cs-cpt.js presents) |
| src/edition/facts.rs:1311 | read_facts_masked_canonical | SNOMED without language relations: dialect masks widen to All | capability | language-refsets | remains at src/edition/facts.rs:1312 |
| src/edition/facts.rs:1314 | read_facts_masked_canonical | DialectsOnly mask for non-SNOMED means no designations | parity | language-refsets | remains at src/edition/facts.rs:1315 |
| src/edition/facts.rs:1319 | read_facts_masked_canonical | Significant mask for non-SNOMED reads all designations | parity | language-refsets | remains at src/edition/facts.rs:1320 |
| src/edition/facts.rs:1334 | read_facts_masked_canonical | RELATEDNAMES2 computed property only for LOINC | capability | loinc-related-names | remains at src/edition/facts.rs:1335 |
| src/edition/facts.rs:1335 | read_facts_masked_canonical | semanticTag computed property only for SNOMED | parity | lookup-property-names | remains at src/edition/facts.rs:1336 |
| src/edition/facts.rs:1338 | read_facts_masked_canonical | load item_use table for SNOMED narrowed designation reads | other | designation-read-plan | remains at src/edition/facts.rs:1339 |
| src/edition/facts.rs:1339 | read_facts_masked_canonical | load item_use table for LOINC designations without related names | other | designation-read-plan | remains at src/edition/facts.rs:1340 |
| src/edition/facts.rs:1342 | read_facts_masked_canonical | load item_use table for LOINC related names only | other | designation-read-plan | remains at src/edition/facts.rs:1343 |
| src/edition/facts.rs:1356 | read_facts_masked_canonical | LOINC RELATEDNAMES2 use id lookup | capability | loinc-related-names | remains at src/edition/facts.rs:1357 |
| src/edition/facts.rs:1359 | read_facts_masked_canonical | SNOMED FSN use id lookup | capability | sct-description-types | remains at src/edition/facts.rs:1360 |
| src/edition/facts.rs:1360 | read_facts_masked_canonical | SNOMED synonym use id lookup | capability | sct-description-types | remains at src/edition/facts.rs:1361 |
| src/edition/facts.rs:1405 | read_facts_masked_canonical | SNOMED text definitions not returned as $lookup definition | parity | lookup-definition | remains at src/edition/facts.rs:1406 |
| src/edition/facts.rs:1443 | read_facts_masked_canonical | SNOMED semanticTag read from FSN when no designations wanted | parity | lookup-property-names | remains at src/edition/facts.rs:1444 |
| src/edition/facts.rs:1477 | read_facts_masked_canonical | LOINC RELATEDNAMES2 property read when no designations wanted | capability | loinc-related-names | remains at src/edition/facts.rs:1478 |
| src/edition/facts.rs:1502 | read_facts_masked_canonical | SNOMED item query unordered unless distinct texts | parity | designation-order | remains at src/edition/facts.rs:1503 |
| src/edition/facts.rs:1504 | read_facts_masked_canonical | SNOMED item query ordered by rank when distinct | parity | designation-order | remains at src/edition/facts.rs:1505 |
| src/edition/facts.rs:1509 | read_facts_masked_canonical | RxNorm designations include inactive atoms | parity | rxnorm-status | remains at src/edition/facts.rs:1510 |
| src/edition/facts.rs:1515 | read_facts_masked_canonical | LOINC related names skipped from designations | capability | loinc-related-names | remains at src/edition/facts.rs:1516 |
| src/edition/facts.rs:1552 | read_facts_masked_canonical | SNOMED significant/dialect masks read FSN + rank<=1 synonyms only | parity | language-refsets | remains at src/edition/facts.rs:1553 |
| src/edition/facts.rs:1634 | read_facts_masked_canonical | SNOMED preferred-synonym candidates collected | capability | language-refsets | remains at src/edition/facts.rs:1635 |
| src/edition/facts.rs:1653 | read_facts_masked_canonical | SNOMED rows collected for refset ranking | parity | designation-order | remains at src/edition/facts.rs:1654 |
| src/edition/facts.rs:1681 | read_facts_masked_canonical | LOINC RELATEDNAMES2 designation also a property | capability | loinc-related-names | remains at src/edition/facts.rs:1682 |
| src/edition/facts.rs:1709 | read_facts_masked_canonical | SNOMED preferred_in / dialect display computation | capability | language-refsets | remains at src/edition/facts.rs:1710 |
| src/edition/facts.rs:1836 | read_facts_masked_canonical | non-SNOMED: display designation first, uses dropped | parity | designation-order | remains at src/edition/facts.rs:1837 |
| src/edition/facts.rs:1840 | read_facts_masked_canonical | LOINC drop related names and sort designations | parity | designation-order | remains at src/edition/facts.rs:1841 |
| src/edition/facts.rs:1855 | read_facts_masked_canonical | LOINC fact lookup_name = title or name | parity | lookup-name | remains at src/edition/facts.rs:1856 |
| src/edition/facts.rs:1888 | read_facts_masked_canonical | SNOMED link SQL: by_target order + attribute display parts | parity | js-link-order | remains at src/edition/facts.rs:1889 |
| src/edition/facts.rs:1906 | read_facts_masked_canonical | LOINC/OMOP links read target display | parity | property-value-shape | remains at src/edition/facts.rs:1907 |
| src/edition/facts.rs:1921 | read_facts_masked_canonical | OMOP link order fallback (numeric target) without meta linkOrder | parity | js-link-order | moved into `order::link_and_search_order` fallback |
| src/edition/facts.rs:1926 | read_facts_masked_canonical | LOINC link order fallback (seq) without meta linkOrder | parity | js-link-order | moved into `order::link_and_search_order` fallback |
| src/edition/facts.rs:1930 | read_facts_masked_canonical | ICD-11 link order fallback (property, seq) | parity | js-link-order | moved into `order::link_and_search_order` fallback |
| src/edition/facts.rs:1971 | read_facts_masked_canonical | LOINC CLASS property as string label with partCode part | parity | property-value-shape | remains at src/edition/facts.rs:1962 |
| src/edition/facts.rs:1978 | read_facts_masked_canonical | OMOP link properties as Coding with display | parity | property-value-shape | remains at src/edition/facts.rs:1969 |
| src/edition/facts.rs:1988 | read_facts_masked_canonical | SNOMED reported property names, sufficientlyDefined boolean, parts | parity | lookup-property-names | remains at src/edition/facts.rs:1979 |
| src/edition/facts.rs:2027 | read_facts_masked_canonical | SNOMED literal SQL with attribute display | parity | property-value-shape | remains at src/edition/facts.rs:2018 |
| src/edition/facts.rs:2077 | read_facts_masked_canonical | LOINC literals as strings, CLASSTYPE description part | parity | property-value-shape | remains at src/edition/facts.rs:2068 |
| src/edition/facts.rs:2110 | read_facts_masked_canonical | SNOMED concrete values: code-display part, integer vs decimal | parity | property-value-shape | remains at src/edition/facts.rs:2101 |
| src/edition/facts.rs:2143 | read_facts_masked_canonical | SNOMED computed child, loinc identifier and semanticTag properties | parity | lookup-property-names | remains at src/edition/facts.rs:2134 |
| src/edition/facts.rs:2208 | read_facts_masked_canonical | inverse child/AnswerList links for systems other than SNOMED | other | inverse-links | remains at src/edition/facts.rs:2199 |
| src/edition/facts.rs:2209 | read_facts_masked_canonical | RxNorm excluded from inverse child/AnswerList links | other | inverse-links | remains at src/edition/facts.rs:2200 |
| src/edition/facts.rs:2294 | read_facts_masked_canonical | LOINC parent/child properties in link-row order | parity | property-order | remains at src/edition/facts.rs:2285 |
| src/edition/facts.rs:2342 | read_facts_masked_canonical | LOINC Answer properties in answer-list sequence | parity | property-order | remains at src/edition/facts.rs:2333 |
| src/edition/facts.rs:2389 | read_facts_masked_canonical | RxNorm properties sorted by code then value | parity | property-order | remains at src/edition/facts.rs:2380 |
| src/edition/facts.rs:2394 | read_facts_masked_canonical | SNOMED concrete attributes sorted after others by code | parity | property-order | remains at src/edition/facts.rs:2385 |
| src/edition/facts.rs:2454 | read_facts_masked_canonical | SNOMED expression codes get expression facts | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition/filters.rs:171 | clause_order | SNOMED concept in a,b,c: list in written order unless a refset | parity | rank-order | remains at src/edition/filters.rs:171 |
| src/edition/filters.rs:190 | clause_order | LOINC refset/answers-for = LL list: answer-list sequence order | parity | rank-order | remains at src/edition/filters.rs:190 |
| src/edition/filters.rs:194 | clause_order | SNOMED child-of: release (seq) order | parity | rank-order | remains at src/edition/filters.rs:194 |
| src/edition/filters.rs:195 | clause_order | SNOMED generalizes: upward BFS order | parity | rank-order | remains at src/edition/filters.rs:195 |
| src/edition/filters.rs:196 | clause_order | LOINC answers-for = term: order of its answer lists | parity | rank-order | remains at src/edition/filters.rs:196 |
| src/edition/filters.rs:502 | regex_point | SNOMED display regex point test over FSN/synonyms in search language | parity | display-regex | remains at src/edition/filters.rs:502 |
| src/edition/filters.rs:533 | regex_point | OMOP regex point test deferred to Edition::filter | other | special-filter-dispatch | remains at src/edition/filters.rs:533 |
| src/edition/filters.rs:534 | regex_point | LOINC CLASSTYPE/child/AnswerList regex point test deferred | other | special-filter-dispatch | remains at src/edition/filters.rs:534 |
| src/edition/filters.rs:535 | regex_point | RxNorm RB/RN/RO regex point test deferred | other | special-filter-dispatch | remains at src/edition/filters.rs:535 |
| src/edition/filters.rs:805 | normalize_ext_prop | RxNorm TTY/SAB/STY accepted in any case in VCL properties | parity | case-insensitive-props | remains at src/edition/filters.rs:805 |
| src/edition/filters.rs:809 | normalize_ext_prop | LOINC answer-list property alias for Answer | parity | filter-property-alias | remains at src/edition/filters.rs:809 |
| src/edition/filters.rs:816 | resolve_ext_prop | CPT and UNII: no VCL of / set-in properties | other | understood-filters | remains at src/edition/filters.rs:817 |
| src/edition/filters.rs:827 | resolve_ext_prop | LOINC ancestor resolves to its closure property | capability | loinc-ancestor-filter | remains at src/edition/filters.rs:827 |
| src/edition/filters.rs:833 | resolve_ext_prop | LOINC answers-for resolves to its property | parity | loinc-answer-lists | remains at src/edition/filters.rs:833 |
| src/edition/filters.rs:862 | resolve_ext_prop | LOINC relationship absent from release resolves to empty | parity | loinc-relationships | remains at src/edition/filters.rs:862 |
| src/edition/filters.rs:933 | of_targets | RxNorm of-targets restricted to live concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition/filters.rs:944 | forward_link_targets | RxNorm all-source link targets only from live subjects | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition/filters.rs:968 | forward_link_targets | LOINC ancestor all-source targets read from link table, not ix_set | other | loinc-ancestor-filter | remains at src/edition/filters.rs:968 |
| src/edition/filters.rs:1198 | prop_in_ids | RxNorm property-in-ids result restricted to live concepts | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition/filters.rs:1230 | prop_in_values | RxNorm literal property-in result restricted to live | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition/filters.rs:1254 | prop_in_values | RxNorm both-shape property-in result restricted to live | parity | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/edition/filters.rs:1324 | literal_prop_in_values | case-insensitive literal values for LOINC/RxNorm/SNOMED | parity | case-insensitive-values | remains at src/edition/filters.rs:1324 |
| src/edition/filters.rs:1330 | literal_prop_in_values | LOINC CLASSTYPE label mapped to code | parity | loinc-classtype-labels | remains at src/edition/filters.rs:1330 |
| src/edition/filters.rs:1335 | literal_prop_in_values | LOINC ORDER_OBS case-folded | parity | case-insensitive-values | remains at src/edition/filters.rs:1335 |
| src/edition/filters.rs:1343 | literal_prop_in_values | LOINC STATUS NotStated selects concepts without STATUS | parity | loinc-status-notstated | remains at src/edition/filters.rs:1343 |
| src/edition/filters.rs:1355 | literal_prop_in_values | LOINC STATUS NotStated (large value set path) | parity | loinc-status-notstated | remains at src/edition/filters.rs:1355 |
| src/edition/format1.rs:994 | open_t1 | SNOMED edition module 31000003106 named "SNOMED CT Test Edition" | parity | resource-metadata | remains at src/edition/format1.rs:1002 |
| src/edition/format1.rs:996 | open_t1 | unnamed SNOMED edition named "SNOMED CT Unknown Edition" | parity | resource-metadata | remains at src/edition/format1.rs:1004 |
| src/edition/format1.rs:1010 | open_t1 | reject behaviour.grammar "snomed" on a non-SNOMED file | other | has-postcoordination | remains at src/edition/format1.rs:1018 |
| src/edition/format1.rs:1019 | open_t1 | RxNorm files need no stored walk order | capability | no-hierarchy | remains at src/edition/format1.rs:1027 |
| src/edition/format1.rs:1105 | open_t1 | narrowed_designation_read only for LOINC | parity | loinc-display-designation | remains at src/edition/format1.rs:1120 |
| src/edition/format1.rs:1112 | open_t1 | expansionOrder "stored" ignored for SNOMED/LOINC/RxNorm (built-in rules) | parity | rank-order | moved into `order::js_order` fallback |
| src/edition/format1.rs:1148 | open_t1 | SNOMED without displayContexts defaults to US English relation | parity | language-refsets | remains at src/edition/format1.rs:1168 |
| src/edition/format1.rs:1186 | open_t1 | LOINC gets the fixed implicit ConceptMaps list | parity | implicit-maps | remains at src/edition/format1.rs:1206 |
| src/edition/format1.rs:1199 | open_t1 | OMOP gets fixed implicit ConceptMaps list | parity | implicit-maps | remains at src/edition/format1.rs:1219 |
| src/edition/format1.rs:1212 | open_t1 | behaviour.lookupName title handled here except for LOINC | other | lookup-name | remains at src/edition/format1.rs:1232 |
| src/edition/maps.rs:50 | map_translations | OMOP translates only its own concepts | parity | translation-scope | remains at src/edition/maps.rs:50 |
| src/edition/maps.rs:164 | identifier_modules | identifier-module maps only for SNOMED with identifier schemes | capability | sct-identifier-maps | remains at src/edition/maps.rs:164 |
| src/edition/property_names.rs:84 | new | built-in property READS table rows apply by system (None = non-SNOMED) | parity | lookup-property-names | remains at src/edition/property_names.rs:84 |
| src/edition/property_names.rs:91 | new | map properties are lookup properties except for SNOMED | parity | lookup-property-names | remains at src/edition/property_names.rs:91 |
| src/edition/property_names.rs:104 | new | SNOMED reported names (parent, moduleId, sufficientlyDefined) and named-only | parity | lookup-property-names | remains at src/edition/property_names.rs:104 |
| src/edition/property_names.rs:113 | new | LOINC STATUS always reported and is the status literal | parity | lookup-property-names | remains at src/edition/property_names.rs:113 |
| src/edition/property_names.rs:116 | new | RxNorm links named-only, @-links and SUPPRESS hidden | parity | lookup-property-names | remains at src/edition/property_names.rs:116 |
| src/edition/property_names.rs:125 | new | NDC kind is filter-only | parity | lookup-property-names | remains at src/edition/property_names.rs:125 |
| src/edition/property_names.rs:127 | new | ICD-11 residual is filter-only | parity | lookup-property-names | remains at src/edition/property_names.rs:127 |
| src/edition/search.rs:294 | search_language | RxNorm text search always in English | parity | search-language | remains at src/edition/search.rs:294 |
| src/edition/search.rs:696 | search_scores_reading | LOINC search ties not broken by code | parity | rank-order | remains at src/edition/search.rs:696 |
| src/edition/search.rs:714 | search_scores_reading | SNOMED numeric query: concept-id prefix search | parity | text-search-impl | remains at src/edition/search.rs:714 |
| src/edition/search.rs:742 | search_scores_reading | non-SNOMED: case-folded code-prefix search incl. aliases | parity | text-search-impl | remains at src/edition/search.rs:742 |
| src/edition/search.rs:819 | search_scores_reading | SNOMED one-token search uses edition-wide word cutoff | parity | text-search-impl | remains at src/edition/search.rs:819 |
| src/edition/search.rs:908 | search_scores_reading | concept display searched only for LOINC in English | parity | text-search-impl | remains at src/edition/search.rs:908 |
| src/edition/search.rs:922 | search_scores_reading | SNOMED non-ASCII folded-name candidates | other | text-search-impl | remains at src/edition/search.rs:922 |
| src/edition/search.rs:944 | search_scores_reading | SNOMED search reads active descriptions only | parity | text-search-impl | remains at src/edition/search.rs:944 |
| src/edition/search.rs:946 | search_scores_reading | LOINC search excludes RELATEDNAMES2 | parity | loinc-related-names | remains at src/edition/search.rs:946 |
| src/edition/search.rs:948 | search_scores_reading | ICD-11 search kinds title/indexTerm/inclusion/FSN | parity | text-search-impl | remains at src/edition/search.rs:948 |
| src/edition/search.rs:963 | search_scores_reading | LOINC kept language names restrict item rows | other | loinc-search-names | remains at src/edition/search.rs:963 |
| src/edition/search.rs:1044 | search_scores_reading | SNOMED inactive concepts never scored | parity | text-search-impl | remains at src/edition/search.rs:1044 |
| src/edition/search.rs:1059 | search_scores_reading | SNOMED term ranking flag differs | parity | text-search-impl | remains at src/edition/search.rs:1059 |
| src/edition/search.rs:1073 | finish_search_scores | SNOMED scores limited to active concepts | parity | text-search-impl | remains at src/edition/search.rs:1073 |
| src/edition/search.rs:1078 | finish_search_scores | RxNorm scores limited to searchable concepts (non-SY source atom) | parity | text-search-impl | remains at src/edition/search.rs:1078 |
| src/edition/search.rs:1092 | rank_scores | LOINC search tie-break | parity | rank-order | remains at src/edition/search.rs:1092 |
| src/edition/search.rs:1100 | rank_scores | ICD-11 URL: rank tie-break without meta searchTieBreak | parity | rank-order | moved into `order::link_and_search_order` fallback |
| src/edition/selection.rs:134 | text_scope | SNOMED ECL filter text scope via ECL | capability | has-ecl | converted: `config.snomed_grammar` |
| src/edition/selection.rs:165 | is_wildcard_or_expressions | SNOMED ECL * treated as no restriction | capability | has-ecl | converted: `config.snomed_grammar` |
| src/edition/selection.rs:179 | filter_count_fast | O(1) closure count only for SNOMED | other | named-fast-path | remains at src/edition/selection.rs:179 |
| src/edition/selection.rs:297 | union_page_excluding_ids | CPT: no id-based exclusion page | dead | cpt-provider | removed (dead) |
| src/edition/selection.rs:389 | filter_predicate | CPT: no id predicate | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/selection.rs:449 | listed_id_bits | CPT: no listed id bitmap | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/stored.rs:7 | stored_value_set_urls | CPT file has no stored ValueSets | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/stored.rs:23 | stored_value_set | CPT file has no stored ValueSet | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/typed.rs:356 | window_ids | CPT: no id window | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/typed.rs:384 | window_ids_page | CPT: no id window page | capability | cpt-provider | removed (tx-terminology/1 CPT file has ids) |
| src/edition/typed_bulk.rs:47 | supports_flat_expansion | flat expansion rows only for LOINC/SNOMED/RxNorm | other | named-fast-path | remains at src/edition/typed_bulk.rs:47 |
| src/edition/typed_bulk.rs:169 | read_expansion_displays | SNOMED expressions disable mapped displays | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition/typed_bulk.rs:250 | flat_expansion_rows_with_ids | SNOMED expressions disable flat rows | capability | has-postcoordination | converted: `config.snomed_grammar` |
| src/edition/typed_bulk.rs:320 | sql_posting_window | posting-window page only for RxNorm without walk | other | walk-layout | remains at src/edition/typed_bulk.rs:320 |
| src/engine.rs:45 | unknown_code_message | SNOMED unknown-code message always names version and edition | parity | message-wording | remains at src/engine.rs:45 |
| src/engine/compose.rs:753 | unknown_filter_codes | SNOMED constraint filter: ECL syntax checked before expansion | capability | has-ecl | remains at src/engine/compose.rs:753 |
| src/engine/compose.rs:824 | implicit | http://loinc.org/vs[/code] URLs map to LOINC implicit value sets | capability | implicit-valuesets | remains at src/engine/compose.rs:824 |
| src/engine/compose.rs:832 | implicit | SNOMED edition URL base becomes the include version | capability | implicit-valuesets | remains at src/engine/compose.rs:832 |
| src/engine/compose.rs:835 | implicit | LOINC /vs/LL.. = answer list refset, /vs/LP.. = ancestor filter | capability | implicit-valuesets | remains at src/engine/compose.rs:835 |
| src/engine/compose.rs:848 | implicit | ?fhir_vs forms only for SNOMED | parity | implicit-valuesets | remains at src/engine/compose.rs:848 |
| src/engine/compose.rs:932 | resolved_implicit | LOINC implicit value set names | parity | implicit-valuesets | remains at src/engine/compose.rs:932 |
| src/engine/compose.rs:1026 | resolve_implicit | SNOMED implicit VS: xsct fallback and latest release of edition | capability | sct-version-uri | remains at src/engine/compose.rs:1026 |
| src/engine/compose.rs:2223 | compile | SNOMED ECL that does not compile is FILTER_NOT_UNDERSTOOD in validation | parity | has-ecl | remains at src/engine/compose.rs:2223 |
| src/engine/compose.rs:2249 | compile | native SNOMED concept in list: unknown operand invalidates the filter | parity | sct-in-list-parsing | remains at src/engine/compose.rs:2249 |
| src/engine/compose.rs:2338 | compile | whole-system UNII include selects nothing | parity | unii-not-enumerable | remains at src/engine/compose.rs:2338 |
| src/engine/compose.rs:2784 | whole_system | SNOMED ?fhir_vs with ECL * counts as whole system | capability | implicit-valuesets | remains at src/engine/compose.rs:2784 |
| src/engine/expand.rs:2648 | cpt_clause | CPT includes subject to 1000-code expansion cap | parity | cpt-expand-cap | remains at src/engine/expand.rs:2648 |
| src/engine/expand.rs:3028 | expand_value_set | OMOP whole-system include refused | parity | omop-provider | remains at src/engine/expand.rs:3028 |
| src/engine/expand.rs:3635 | expand_value_set | SNOMED normal forms batched for expansion rows | capability | has-normal-form | remains at src/engine/expand.rs:3649 |
| src/engine/expand.rs:3671 | expand_value_set | LOINC map properties batched for expansion rows | other | loinc-maps | remains at src/engine/expand.rs:3685 |
| src/engine/expand.rs:3913 | expand_value_set | ICD-11 (and UCUM, BCP47) keep duplicate designations | parity | expansion-designations | remains at src/engine/expand.rs:3927 |
| src/engine/expand.rs:3954 | expand_value_set | SNOMED localized row: base display designation in edition default language | parity | expansion-designations | remains at src/engine/expand.rs:3968 |
| src/engine/expand.rs:3976 | expand_value_set | UNII designation without use treated as the preferred display | parity | expansion-designations | remains at src/engine/expand.rs:3990 |
| src/engine/expand.rs:4048 | expand_value_set | ICD-11 built-in property URIs when file has none | parity | property-uris | remains at src/engine/expand.rs:4062 |
| src/engine/expand.rs:4147 | expand_value_set | LOINC STATUS property is the expansion status | capability | loinc-status | remains at src/engine/expand.rs:4161 |
| src/engine/expand.rs:4152 | expand_value_set | native RxNorm inactive row status (obsolete/archived) | parity | rxnorm-status | remains at src/engine/expand.rs:4166 |
| src/engine/expand.rs:4243 | expand_value_set | SNOMED normalForm properties added to rows | capability | has-normal-form | remains at src/engine/expand.rs:4257 |
| src/engine/expand.rs:4269 | expand_value_set | LOINC map properties added to rows | other | loinc-maps | remains at src/engine/expand.rs:4283 |
| src/engine/expand.rs:4569 | mapped_page | hierarchical expansion: SNOMED/LOINC rows never nested | parity | no-nesting | remains at src/engine/expand.rs:4583 |
| src/engine/expand/edition_run.rs:863 | is_validated_native_leaf | CPT includes not validated native leaves | capability | cpt-provider | remains at src/engine/expand/edition_run.rs:863 |
| src/engine/expand/edition_run.rs:1597 | direct_compose | RxNorm targets excluded from post-page-full counting fast path | other | rxnorm-live | converted (`behaviour.domain`, `Config::domain`) |
| src/engine/lookup.rs:123 | lookup | RxNorm $lookup without properties omits links | parity | named-only-links | remains at src/engine/lookup.rs:123 |
| src/engine/lookup.rs:168 | lookup | native LOINC: mapping properties, relationship descriptions, en designation dedupe | parity | property-value-shape | remains at src/engine/lookup.rs:168 |
| src/engine/lookup.rs:196 | lookup | SNOMED $lookup designations in rank/release order incl. retired | parity | designation-order | remains at src/engine/lookup.rs:196 |
| src/engine/lookup.rs:403 | lookup | native CPT $lookup adds AMA copyright property | parity | cpt-copyright | remains at src/engine/lookup.rs:409 |
| src/engine/lookup.rs:449 | lookup | SNOMED expression refinement suffix for refinement properties | capability | has-postcoordination | remains at src/engine/lookup.rs:449 |
| src/engine/lookup.rs:505 | lookup | CPT code:modifier lists modifier properties | capability | cpt-modifiers | converted: `config.cpt_grammar` at src/engine/lookup.rs:516 |
| src/engine/lookup.rs:509 | lookup | SNOMED expression refinement properties always listed after normal forms | parity | has-postcoordination | remains at src/engine/lookup.rs:509 |
| src/engine/lookup.rs:574 | lookup | ICD-11 $lookup property order | parity | property-order | remains at src/engine/lookup.rs:574 |
| src/engine/lookup.rs:603 | lookup | NDC $lookup property order | parity | property-order | remains at src/engine/lookup.rs:603 |
| src/engine/lookup.rs:723 | lookup | SNOMED: display-language warning for every language | parity | message-wording | remains at src/engine/lookup.rs:723 |
| src/engine/subsumes.rs:113 | run | SNOMED expression codes: FHIRsmith grammar errors as unknown codes | parity | has-postcoordination | remains at src/engine/subsumes.rs:116 |
| src/engine/validate.rs:762 | inspect | SNOMED ?fhir_vs: no filter-locate reason (whole system) | parity | implicit-valuesets | remains at src/engine/validate.rs:762 |
| src/engine/validate.rs:1066 | inspect | native SNOMED/LOINC: annotation display chosen in display language | parity | validate-display | remains at src/engine/validate.rs:1066 |
| src/engine/validate.rs:1086 | inspect | LOINC en-US display is the native display | parity | loinc-display-designation | remains at src/engine/validate.rs:1086 |
| src/engine/validate.rs:1225 | inspect | SNOMED (even resource-backed) display in default language | other | validate-display | remains at src/engine/validate.rs:1225 |
| src/engine/validate.rs:1284 | inspect | designation use SNOMED 900000000000548007 (preferred) counts as display | capability | language-refsets | remains at src/engine/validate.rs:1284 |
| src/engine/validate.rs:1322 | inspect | LOINC designations repeating the display listed separately | parity | validate-display | remains at src/engine/validate.rs:1322 |
| src/engine/validate.rs:1330 | inspect | SNOMED valid displays include all descriptions, retired too | parity | validate-display | remains at src/engine/validate.rs:1330 |
| src/engine/validate.rs:1431 | inspect | SNOMED retired-display detection terms | parity | validate-display | remains at src/engine/validate.rs:1435 |
| src/engine/validate.rs:1443 | inspect | SNOMED retired term lookup | parity | validate-display | remains at src/engine/validate.rs:1447 |
| src/engine/validate.rs:1551 | inspect | LOINC STATUS DEPRECATED gives status deprecated | capability | loinc-status | remains at src/engine/validate.rs:1555 |
| src/engine/validate.rs:1586 | inspect | LOINC inactive status from STATUS | capability | loinc-status | remains at src/engine/validate.rs:1590 |
| src/engine/validate.rs:1593 | inspect | inactive RxNorm status obsolete/archived | parity | rxnorm-status | remains at src/engine/validate.rs:1597 |
| src/engine/validate.rs:1727 | clause_rejection | OMOP filter rejection message | parity | message-wording | remains at src/engine/validate.rs:1731 |
| src/engine/validate.rs:3454 | validate_request | SNOMED ?fhir_vs: unknown code reported before membership | parity | implicit-valuesets | remains at src/engine/validate.rs:3458 |
