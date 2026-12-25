# tx-terminology/1 round 2: open items

Updated 2026-12-04. Rust rounds 2 and 3 are merged to main (2201268, 6317552). JS branch
`sqlite-v2-format-round2` (be5ca218, scratch `task204/js`) is local, not pushed. Spec:
`.agent-scratch/fhirsmith-next/task204/spec2.md`. Rule: plain facts are file data; readers have
no per-system tables and no paths for files built before a key; old files are upgraded.

## Done and checked by the coordinator

- Gate c207 on 4f1f2c7 (`tools/gate/gate.sh`, servers loading `editions-t1r2`): fmt and clippy
  clean, 866 tests, replay 43 R4 / 3 R5 differing vs JS (unchanged), 0 of 3,534 vs the previous
  build, official R4 1903/24/8, R5 1919/8/8 (unchanged).
- JS be5ca218: 24 suites, 699 tests pass; eslint 0 errors, 7 warnings (not checked against base).
- Comparisons against a system constant in non-test Rust: about 146 lines before round 3, 47 after.
- ICD-11 text search now reads the word index (stems): FHIRsmith cs-icd11.js does the same when
  its text index exists (code read: `searchFilter`, icd11-text-index.js stores stems).

Agent-reported, not re-run by the coordinator: answers on every upgraded file equal the previous
main (34 files; 1 of 603 differs on ICD-11 Foundation, "text grade"); cross-reader matrix.

## Not done

| # | item |
|---|---|
| 1 | Round 3 (task 205): the sweep re-done on 4ce79e4 (319 lines, 80 rows; `task205/sweep.md`). Done as data: behaviour keys `domain`, `displayRegex`, `generalizesExcludesSelf`, `wholeActiveOnly`, `lookupDefinition`, `keepDuplicateDesignations`, `plainDesignationIsDisplay`, `wholeSystem`, `locateMessage`/`filterLocateMessage`/`filterCheckMessage`, `versionFormat`, `inactiveDesignations`, `displayDesignation`; catalog columns `name_any_case`, `value_any_case`, `default_value`, `match_display`; `behaviour.filters` `property`/`where`; resource id/name/extension; existing-key rows 24-50. Left as data later, each with its reason in sweep.md: `selects_members`, `value_system`, `presentation`, `item_use.role`, LOINC copyright and RxNorm status rows, LOINC relationship rows, `report_order` for expansions, `associationMaps`, `filterOrder`, `implicitValueSets` |
| 2 | Done (task 205): `includeUses`; one names path |
| 3 | Done (task 205): `item_use.reported_as` |
| 4 | Done (task 205): `semanticTag` literal; the three Rust derivations agreed on all 23 SNOMED CT files; FHIRsmith's regex differs on 3 concepts per edition, 94 in UK editions |
| 5 | Done (task 205): `behaviour.lookupOrder`, `behaviour.implicitMaps`, partial version by `versionAlgorithm` `url` |
| 6 | Both-servers answer comparison: run 2026-12-04 (`tools/js_edition_compat.py`, JS be5ca218, Rust 4f1f2c7 build, the 31 editions of `config/replay.t1.local.json`). 26 of 26 SNOMED CT, LOINC and RxNorm editions agree on every check, no known-difference exceptions. JS refuses the CPT, NDC and three ICD-11 files at startup with the documented reason. OMOP and UNII are not in the manifest and were not compared. The battery is small (9 checks for LOINC) |
| 7 | Remove `tools/tx_terminology.py` and the Python converters |
| 8 | Stemmers the same on both servers |
| 9 | Done: `config/replay.local.json` removed; `config/replay.t1.local.json` is the replay manifest |
| 10 | Done: gate scripts in `tools/gate/` ([README](../../tools/gate/README.md)) |
| 11 | Investigated (task 205): a correct refusal on both servers. RxNorm relationship filters take `CUI:<rxcui>` values (cs-rxnorm.js, sqlite-v2 dialects.js; this server filters.rs `rxnorm_understands`); a bare `161` is FILTER_NOT_UNDERSTOOD, `CUI:161` answers 200. Checked from the stored sweep answers and the code of both, not by a new run |

## For the owner before any format PR

- The JS diff, PR draft (`task204/js-pr-draft.md`) and sweep table.
- SNOMED test and LOINC-extension files show the stored edition name (changes two names).
- JS reader refuses ICD-11 (`textSearch` `icd11`), CPT (grammar) and NDC files, and files without
  `identifier-text`.
- Scorers stay three named algorithms (`snomed`, `loinc`, `rxnorm`); `searchTieBreak` gained
  `code-length`.
- ICD-11 Foundation text search finds stemmed matches ("grade" finds "Grading ..."): 1 replayed
  request changes.
- Stored semanticTag changes JS answers on 3 concepts per SNOMED edition (94 in UK editions).
- Still by system in Rust: `build_indexes` computes rank and ids for SNOMED CT and RxNorm when
  the importer has not written them; sweep rows 50, 70, 72, 76, 81 (`task205/sweep.md`).
- A stale `ix.ix_key.normalForm.stats` key remains in upgraded SNOMED copies (ignored).
