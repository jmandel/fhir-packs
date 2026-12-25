# tx-terminology/1: format audit (writers, readers, installed files)

Read-only audit, 2026-12-03. Nothing outside `task202/` was written; installed files were opened `mode=ro`.

Sources and abbreviations:

- **JS reader**: `task160/js/tx/sqlite-v2/` (`store.js` = ST, `provider.js` = PV, `dialects.js` = DI, `text-index.js` = TI, `orders.js` = OR, `snomed.js`, `engine/compile.js` = CO, `engine/evaluate.js` = EV), `tx/library.js` = LIB, `tx/library/text-match.js` = TM.
- **JS writers**: `tx/importers/sqlite-v2/builder.js` = B, `indexes.js` = IX, `numbering.js` = NUM; importers `import-sct-v2` (RF2), `import-sct-v2-cache` (CACHE), `sct-v2-common` (SCTC), `import-loinc-v2` (LCSV), `import-loinc-v2-classic` (LCL), `import-rxnorm-v2` (RXJ).
- **Rust reader**: `~/hobby/fhirsmith-next/src/` at main f96c4e8 (`edition/format1.rs` = F1, `edition.rs` = ED, `edition/facts.rs` = FA, `edition/filters.rs` = FI, `edition/search.rs` = SE).
- **Rust writer** `crates/tx-import` = TXI (`writer.rs` = W, `importers/*.rs`). **Python converters** `tools/tx_terminology.py` = PY, `convert_{icd11_editions,ndc_edition,omop_edition,unii_edition}.py` = PYI/PYN/PYO/PYU.
- Working notes with fuller tables and line references: `task202/notes-js-reader.md`, `notes-rust-reader.md`, `notes-writers.md`, `notes-capability.md`. Survey: `task202/scripts/survey.py` -> `survey.json`, aggregated in `agg.txt`; `scripts/extra.py`.

**Verification marks.** **V-q**: checked with a query on the installed files (the query is in `scripts/`, or quoted). **V-c**: file:line read in code, either by me or by a sub-audit whose notes give the line. Lines I re-read myself: F1:1005-1070, ST:105-180, NUM:1-40, IX:9-13 and 137-180. **I**: inferred, not checked.

## 0. Installed files (V-q)

There are 31 files in `editions-t1/`: 23 SNOMED CT (`sct-uk-20230412` is present after all), 3 LOINC, RxNorm, NDC, and ICD-11 MMS, ICF and Foundation. No OMOP or UNII file is installed (`fixtures/unii-2024-06-22.db` is 0 bytes).

`provenance.importer` per file:

| importer | files |
|---|---|
| JS `sct-v2` (RF2) | 6: intl 20250201 and 20260701, us 20240301, 20250301 and 20250901, test |
| JS `sct-v2-from-cache` | 17 (`provenance.sourceFormat` fhirsmith-cache-v16, v17, v19 or v21) |
| JS `loinc-v2-classic` | 2.81, 2.82 |
| JS `loinc-v2` (CSV) | 2.83 |
| JS `rxnorm-v2` | rxnorm 03022026 |
| Python `convert_icd11_editions.py` | 3 ICD-11 files |
| Python `convert_ndc_edition.py` | NDC |

**No installed file was written by tx-import.** So nothing that only TXI writes (`descModuleId`/`descEffectiveTime` catalog rows, meta `linkOrder`/`searchTieBreak`, LOINC `ix.ix_order.walk.reached`, RxNorm atom relationships) is present in any of them (V-q: none of these keys or rows occur).

Every file has the same 23 tables, the same columns, the same 8 secondary indexes, `user_version` 1, page size 4096, `sqlite_stat1` (18-29 rows) and no `sqlite_stat4`. Each has exactly one `code_system` row, with `served = 1`.

## 1. Inventory and writer/reader matrix

### 1a. Tables

Column key: "files with rows" counts the 31 installed files. JS read and Rust read say whether the reader reads the table and whether the value changes an answer.

| table | writers | files with rows | JS read | Rust read | flag |
|---|---|---|---|---|---|
| code_system | all | 31 | yes, answer (ST:370) | yes, answer (F1:963) | — |
| meta | all | 31 | yes (ST:372) | yes (F1:1009) | see 1c |
| concept | all | 31 | answer | answer | — |
| item | all | 31 | answer | answer | — |
| item_use | JS, TXI; Python ICD only | 30 (NDC 0) | answer | answer | — |
| property | all | 31 | answer (ST:408-471) | answer (F1:302-421) | — |
| property_member | JS LOINC/RxNorm; TXI LOINC/RxNorm; Python none | 4 (LOINC 2, RxNorm 30 rows) | answer (ST:432) | answer (F1:380) | — |
| link | all | 30 (NDC 0) | answer | answer | — |
| literal | all | 31 | answer | answer | — |
| identifier | SNOMED schemes, ICD (resolves 1), NDC (2/0), RxNorm AUI option | 5 (ICF, MMS, NDC, sct-loinc, sct-test) | answer (locate only, PV:301) | answer (F1:1060, typed.rs:144) | — |
| record | SNOMED, ICD | 25 (SCT 23 + ICF, MMS) | answer | answer | — |
| value_label | LOINC (all LOINC writers) | 3 | answer (ST:483) | answer (F1:1172) | — |
| mapping | LOINC CSV and classic, ICD, OMOP | 3 (ICF, MMS, loinc-2.83 only; 2.81/2.82 have 0) | LOINC dialect only (PV:701-814) | answer (FA:26, maps.rs) | present in some files of a system, not others |
| resource | **no writer** | 0 | never | ValueSet rows only (stored.rs:15) | written by nobody |
| node_extra | **no writer** | 0 | never | never | written by nobody; read by nobody |
| ix_set | IX, W | 31 | answer | answer | see 1f |
| ix_in | IX, W | 29 (NDC, RxNorm 0) | answer | answer | — |
| ix_by_subject | IX, W | 5 | answer (ST:1042) | answer | — |
| ix_order | IX, W, importers | 31 | answer | answer | see 1f |
| ix_key | SNOMED (JS, TXI) | 23 | answer (normalForm) | answer (normalForm) | — |
| ix_word | IX/W for snomed/loinc/rxnorm dialects only | 27 (all 4 ICD/NDC files: 0 rows) | answer | prefilter only (SE:451-538) | content depends on dialect, i.e. on URL |
| ix_text_display / ix_text_item | IX, W | 31 | prefilter (ST:677-710) | prefilter (ED:969, SE:904) | — |
| sqlite_stat1 | all (ANALYZE) | 31 | never read; plans depend on it | never read; QPSG on (ED:516) | implicit (section 3) |

### 1b. Columns

The "files" column gives the installed-file state (V-q). JS and Rust give the read site and the effect: **ans** = changes an answer, **chk** = validated only, **—** = never read.

| column | writers | files | JS | Rust | flag |
|---|---|---|---|---|---|
| code_system.uri, version | all | all | ans | ans | — |
| .name | all | all | ans (PV:1375) | ans (F1:963) | — |
| .title | all | all | ans via lookupName/description (PV:1378) | ans only when lookupName=title and not LOINC (F1:1226) | — |
| .description | all | all | loaded, unused (ST:375) | — | read by nobody |
| .release_date | all | 27 non-null (LOINC 3, ICD 3 NULL) | — | — | read by nobody |
| .content | all ('complete') | all | ans (PV:113) | — (metadata synthesised, catalog.rs:3807) | JS only |
| .case_sensitive | all (1) | all 1 | effectively none (PV:115; lookups always binary) | — (ED:612 always exact) | read by nobody in effect |
| .hierarchy_meaning | all | SCT/LOINC/ICD 'is-a'; RxNorm/NDC NULL | loaded, unused | — | read by nobody |
| .default_language | all | en-US (SCT except es, LOINC, RxNorm); es (sct-es); en (ICD, NDC) | ans: search fallbacks (ST:358, TI:76); designation default is hard-coded 'en' (PV:1380) | ans: SCT search language only (ED:2061) | — |
| .compositional | SNOMED 1; ICD 1/0 (TXI, PY) | SCT 1, MMS/ICF 1, Foundation 0, others NULL | ans: isNotClosed for non-SNOMED (PV:112); SNOMED hard-coded true | — on main (open grammar from behaviour.grammar=icd11, F1:1103) | JS only |
| .served | all (1) | all one row | ans | chk (exactly one, F1:980) | served=0 rows: supported by B, written by nobody |
| .concept_count | all | all | ans (`hi`, ST:380) | ans (universe, ED:964) | never cross-checked against rows (either reader) |
| .active_count | all | all | supplement layers only (layers.js:127) | ans: `id<=active` at ~30 sites | Rust relies on active-first |
| .resource | TXI, Python (ICD/NDC/OMOP/UNII) | 4 (ICD 3, NDC) | — | id and name only (F1:1069-1097) | Rust only |
| concept.* | all | all | ans; code exact BINARY (ST:607) | ans; code exact (ED:612); display NOCASE (ED:969) | — |
| concept.display | importer-derived | all | ans | ans | derived column in a fact table |
| item.kind | all | 0 in all; 1 in SCT (except uk-20230412) and ICD | designation = `kind=0 OR use_id NOT NULL`; definition = `kind=1 AND preferred=1` (ST:400,721) | same (FA:380, typed.rs:244) | — |
| item.external_id | JS/TXI SNOMED, RxNorm | SCT, RxNorm non-null; LOINC, ICD, NDC NULL | ans (ECL `{{D id}}`, ST:690) | ans (SCT designation order, FA:371) | — |
| item.cs_id | all (1) | all 1 | ans (served-only filter) | ans | — |
| item.language | all | all | ans (ST:722) | ans (NULL treated as 'en' in search) | — |
| item.use_id | all | NDC all NULL; ICD mostly NULL | ans | ans | — |
| item.active | all | inactive items: SCT, RxNorm (177,997) | ans | ans; expansion/search paths filter `d.active=1` (FA:1010) | I: may conflict with README "inactive item still a designation" (RxNorm archive atoms) |
| item.preferred | all | SCT, LOINC, ICD, NDC set; RxNorm 0 | definition probe only (ST:400) | ans: definition, preferredForLanguage (FA:1544) | — |
| item.rank | B (SNOMED); TXI SNOMED inline; else NULL | **non-NULL only in SCT**; LOINC/RxNorm/ICD/NDC all NULL | ans: SNOMED only; NULL means recompute (snomed.js:149) | ans: ORDER BY rank (FA:371) | derived column; only SNOMED has it |
| item_use.* | all | all except NDC (0 rows) | ans | ans | use_id order differs between writers (6) |
| property.* | see 1e | | | | |
| link.seq | all | NULL share: SCT ~25%, LOINC ~50%, RxNorm 100%, ICD 0% | ans (order, ST:889) | ans (order, FA:1895) | — |
| link.group_id | all | non-zero only in SCT | ans | ans (LinkCsr u16 limit, refine.rs:117) | — |
| link.active | all | inactive only in SCT | inactive read by sct-main-ecl only | `active=1` everywhere | — |
| literal.value | all | typeof: text everywhere; real in SCT concrete (13-322k rows); integer in ICF/MMS | ans, compared as String/number | ans; kind-5 case variants NOCASE (ED:696) | mixed SQLite types in one column |
| literal.group_id | all | non-zero NDC (repeat index), SCT concrete | ans | ans | — |
| identifier.value | all | MMS 17 integer + text; NDC 640,197 integer + 49,016 text | idValue int/text (ST:66) | id_value int/text (F1:22-32); text-range scan misses INTEGER values (SE:745,781, V-c by sub-audit) | mixed types |
| identifier.resolves | all | ICF/MMS 1; NDC 2 (689,093) and 0 (120); sct-loinc/test 0 | ans | ans; 1 and 2 in one file refused (F1:1059) | — |
| record.seq, target_id, active, fields | SNOMED, ICD | 25 files; active=0 none | ans; target NULL means target is last of fields (ST:957) | ans; ICD/association fields read positionally (stored.rs:50-98, associations.rs:15) | — |
| value_label.* | LOINC | 3 | ans | ans | — |
| mapping.property_id | LOINC CSV, ICD, OMOP | loinc-2.83 all non-null; ICD 0 NULL | — | ans: maps-only property removed from props (F1:1051) | Rust only |
| mapping.version, display, relationship | as above | relationship: ICD all relatedto; loinc-2.83 equivalent/narrower/relatedto/wider | ans (LOINC) | ans | — |
| resource.* | none | 0 | — | ValueSet only | written by nobody |
| node_extra.* | none | 0 | — | — | dead in format |

### 1c. meta keys

Counts are files carrying the key (V-q `agg.txt`).

| key | writers | files | JS read | Rust read | flag |
|---|---|---|---|---|---|
| format | all | 31 (all `tx-terminology/1`) | chk (ST:165) | chk (F1:51) | — |
| languages | all (same SQL, B:509 / W:634 / PY:136) | 31 | ans (ST:495, PV:170) | ans (F1:1237; parse failure means absent) | — |
| displayContexts | SNOMED (JS; TXI) | 23 | ans (ST:390, relations only) | ans (relations, preferred; F1:1086-1151) | JS ignores `.preferred` (I, from notes) |
| moduleDependencies | SNOMED | 23 | ans (snomed.js:850) | ans (F1:1127; parse failure means empty) | — |
| edition | SNOMED | 23 | ans (snomed.js:63,673) | — | JS only |
| titles | TXI, Python ICD | 3 (ICD) | — | ans when lookupName=title and not LOINC (F1:1212) | Rust only (JS cannot load ICD) |
| derived-by-importer | all | 30 (RxNorm none) | — | — | read by nobody; used only by IX rebuild (IX:48) |
| ix.ix_word.format | IX, W | 27 (`text-match/1`; ICD and NDC absent) | gate (ST:1098) | gate (F1:1038) | — |
| ix.ix_order.walk.reached | IX (SNOMED), TXI (SNOMED, LOINC, ICD…), Python | 27 (SCT, ICD, NDC; **LOINC none**, RxNorm none) | ans (OR:124) | ans; walk or `reached` required except RxNorm (F1:1019-1036) | present for LOINC only when TXI writes it |
| ix.ix_key.normalForm.stats | SNOMED | 23 | ignored | ignored | read by nobody (informational) |
| provenance.importer, builtAt, sources, importerStats | all | 31 | excluded (ST:372) | excluded (F1:1010) | read by nobody (informational) |
| provenance.node / .python / .timings / .sourceFormat | JS / Python / JS / cache + TXI SNOMED | 27 / 4 / 27 / 17 | excluded | excluded | read by nobody |
| linkOrder | **TXI only** (LOINC seq, ICD property-seq, OMOP target-int) | 0 | ignored (not behaviour.) | ans (F1:1261, FA:1912); unknown value falls back silently | Rust only; not in schema/README; no installed file has it |
| searchTieBreak | **TXI only** (ICD rank) | 0 | ignored | ans (SE:1094) | Rust only; not in schema/README |
| any other key | — | 0 | loaded, ignored | loaded, ignored | silently accepted |

### 1d. behaviour.* keys

Both readers validate every key at open: JS in BEHAVIOUR (ST:109-151, re-read), Rust in `Behaviour::read` (F1:131-218). An unknown key or value is refused in both.

| key | files (value) | writers | JS effect | Rust effect | flag |
|---|---|---|---|---|---|
| grammar | 23 SCT "snomed"; MMS, ICF "icd11"; Foundation absent | JS SCT; TXI/PY ICD | "snomed" selects the SNOMED factory (index.js:23); "icd11" validated, unused | "snomed": refusal check on non-SCT only, SNOMED logic chosen by URL on main (F1:1017); "icd11": post-coordination + open grammar (F1:1102) | same key, different mechanism; JS validated-but-unused for icd11 |
| expansionOrder | SCT "stored-self-first"; LOINC, RxNorm, NDC "stored"; ICD absent | all | ans, all files (PV:1350) | ans only for "stored" on systems other than SCT/LOINC/RxNorm (F1:1111); otherwise checked, the server's own rule | Rust: checked; the server's own rule for 3 systems |
| lookupName | LOINC, ICD "title" | JS LOINC; TXI/PY ICD | ans (non-SNOMED) | ans except LOINC (URL rule) | — |
| description | LOINC "name" | JS LOINC | ans (non-SNOMED) | checked; the server's own rule | Rust validated-but-unused |
| versionAlgorithm | LOINC "natural", RxNorm "date" | JS | ans (PV:1393); SNOMED overrides | checked; the server's own rule | Rust validated-but-unused; "date" does not say MMDDYYYY |
| designationUses | RxNorm "drop" | JS | ans only in RxNorm dialect branch (PV:483) | checked; the server's own rule | Rust validated-but-unused; JS ignores it outside RxNorm |
| distinctDesignationTexts | RxNorm true | JS | ans (ST:758) | ans (FA:384) | both |
| lookupSkipsMixedLinks | SCT true | JS | ans (ST:453) | ans (F1:520) | both |
| aliasProperty | MMS, ICF | TXI/PY | validated, unused | ans (validate.rs:868) | JS validated-but-unused (JS cannot load ICD: LIB:83-87) |
| aliasExtension | 3 ICD | TXI/PY | validated, unused | ans | same |
| preferredForLanguage | 3 ICD, NDC (writers also OMOP/UNII) | TXI/PY | validated, unused | ans (FA:1516) | same; README omits OMOP/UNII |
| aliasLiterals | NDC | TXI/PY | validated, unused | ans (alias_codes.rs:26) | same |
| filters | NDC | TXI/PY | validated, unused | ans (filter_rules, FI:819) | same |

At build time, only the JS builder validates behaviour keys (B:504). TXI and Python write them unchecked (notes-writers §3).

### 1e. property catalog

All 31 files have all 24 columns. Enum distributions summed per system (V-q):

| column | SCT (23 files) | LOINC (3) | RxNorm | ICD (3) | NDC |
|---|---|---|---|---|---|
| shape | link 3073, literal 85, record 1273, identifier 2, both 2 | link 108, literal 30, union 3 | link 57, literal 4, union 3 | link 6, literal 27, identifier 3, record 6 | literal 34, identifier 1 |
| role | language 74, NULL rest | NULL | NULL | NULL | NULL |
| fhir_type | dateTime 23, decimal 62, boolean 1, string 1, NULL | string 30 | code 4 | Coding 3, boolean 3, code 12, string 9 | string 34 |
| subject_kind | concept 4296, item 115, both 1, NULL 23 | concept 132, NULL 9 | concept 36, NULL 28 | concept 27, NULL 15 | concept 35 |
| target_kind | concept 3527, both 1 | concept 102 | concept 32 | concept 5 | — |
| subsumption=1 | 23 (one per file) | 3 | 0 | 3 | 0 |
| filterable=0 | 23 | 3 | 5 | 15 | 32 |
| refinable=1 | 3068 | 0 | 0 | 0 | 0 |
| wildcard=1 | 3045 | 0 | 50 | 0 | 0 |
| by_target=1 | 3006 | 3 | 0 | 3 | 0 |
| by_subject=1 | 2 | 0 | 0 | 3 | 1 |
| ordered=1 | 0 | 3 (Answer) | 0 | 0 | 0 |
| report | NULL | NULL | NULL | named 9, always 2 | named 1 |
| filter_ops | NULL | NULL | `["=","in"]` 59 | NULL | NULL |
| closure_from set | 0 | 3 | 0 | 0 | 0 |
| inverse_of set | 23 | 6 | 0 | 3 | 0 |
| n_rows=0 | 23 (child) | 9 | 28 | 15 | 0 |

Reads per column (V-c):

| column | JS | Rust | flag |
|---|---|---|---|
| code, id, cs_id, shape, concept_id, subsumption, closure_from, filterable, refinable, inverse_of, ordered, fields | ans | ans | both. Unknown shape: JS treats it as literal; Rust refuses (F1:311) |
| role | ans ('language' only) | ans ('language' only) | other values silently accepted by both |
| fhir_type | ans (CO:259) | ans (FA:2029, refine.rs:1166) | writers emit `date` (OMOP), which B's LITERAL_TYPES rejects (B:54); no reader validates |
| subject_kind | ans (item/both projection, ST:929) | ans (F1:751) | free text in both |
| target_kind | — | — | **read by nobody** |
| n_rows | — | — | **read by nobody** |
| uri | generic dialect only, unreachable (PV:1289) | ans only when a property has report=always (F1:1153) | effectively Rust/ICD only |
| display | ans (SNOMED fallback, snomed.js:340) | — | JS only |
| wildcard | ans (CO:772) | — (ECL `*` uses refinable) | JS only; RxNorm has 50 wildcard=1 rows that no ECL path reaches |
| by_target | ans (ordering gate, ST:404,516) | ORDER BY key only (FA:1895); ix_in read without checking it | neither reader uses it to decide what ix_in holds |
| by_subject | loaded, never consulted (ix_by_subject read unconditionally, ST:1042) | — | **read by nobody** |
| filter_ops | chk all; ans RxNorm dialect only (DI:207) | chk all; ans RxNorm only (FI:397) | validated, used for one system |
| report | **chk only, never used** (ST:428) | ans (F1:1075, property_names.rs:101) | Rust only |

`property_member`: both readers read it and drop rows that name unknown ids (ST:434, F1:380).

Property ids are file-local: 252 of 964 SNOMED property codes have different ids in different SNOMED files (V-q `extra.py`). Both readers re-read ids at each open. Rust caches are keyed by file path and assume the file is immutable while the server runs (native_filters.rs:25).

### 1f. Index kinds

| index | writers | files (V-q) | JS | Rust | flag |
|---|---|---|---|---|---|
| ix_set kind 1 all | IX, W | 31 | ans (ST:293) | — (universe from concept_count) | JS only |
| kind 2 active | IX, W | 31 | ans (ST:294) | — (`id<=active_count`) | JS only; Rust depends on active-first |
| kind 3 leaf | IX, W | 31 (NDC, RxNorm too, without a hierarchy) | ans | ans | — |
| kind 4 descendants (vk 1) | IX, W | 29 (not NDC, RxNorm) | ans | ans | anchor excluded (unstated in schema) |
| kind 5 vk 1 (node) | IX, W | 28 | ans | ans | LOINC `ancestor` filterable=1 with 0 kind-5 sets: IX skips closure sources (IX:163-165), not in README rule |
| kind 5 vk 2 (literal) | IX, W | 30 (not Foundation) | ans | ans | — |
| kind 6 has property | IX, W | 31 | ans | ans | — |
| kind 7 record members | IX, W | 25 (SCT 23, ICF, MMS) | ans | ans | — |
| ix_set.card | IX, W | all | ans for unions only (ST:584) | — (Roaring header) | — |
| ix_order rank, ids | IX for snomed/rxnorm dialects; importer for LOINC/NDC | SCT 23, LOINC 3, RxNorm, NDC; not ICD | ans when expansionOrder≠ids | rank ans (ED:3149); ids ans (SCT paging, ED:2793) | — |
| ix_order walk | importer (SCT, LOINC, ICD, NDC) | 30 (RxNorm none) | ans (OR:111) | **required at open for non-RxNorm** (F1:1019) | the Rust requirement is not in the schema; the RxNorm exemption is by URL |
| ix_order active | IX/W when walk's active entries are not a prefix | 4 (LOINC 3, NDC) | — | ans (F1:1037, ED:2869) | Rust only |
| ix_order hier_start, hier | LCSV option (hierarchyArrays) | **0 files** | ans when present (OR:136) | — | in practice written by nobody; JS only |
| ix_key normalForm | SNOMED | 23 | ans | ans | — |
| ix_word + '' counts row | IX/W, three dialects | SCT 23 (with '' rows), LOINC 3, RxNorm (no '' rows) | ans: candidate source and SCT cutoff | prefilter plus SCT '' row required for one-token search (SE:827) | ICD and NDC have no word index |
| ix_text_display / ix_text_item | IX, W | 31 | prefilter | prefilter | — |

### 1g. Flag summary

- **Written by nobody:** `resource` rows, `node_extra`, `code_system` served=0 rows, ix_order `hier_start`/`hier` (no installed file has them; LCSV writes them only on option).
- **Read by nobody:** `code_system.release_date`, `.description` (JS loads it but never uses it), `.hierarchy_meaning`, `.case_sensitive` (in effect); `property.target_kind`, `.n_rows`, `.by_subject`; `node_extra`; meta `derived-by-importer` (except by IX at rebuild), `provenance.*`, `ix.ix_key.normalForm.stats`.
- **Read by one server only:**
  - JS only: `code_system.content` and `.compositional` (on main), `property.display`, `.wildcard`, ix_set kinds 1 and 2, ix_order hier, meta `edition`.
  - Rust only: `code_system.resource`, `property.uri`, `.report`, `mapping.property_id`, ix_order `active`, meta `titles`, `linkOrder`, `searchTieBreak`, `descModuleId`/`descEffectiveTime` catalog rows.
- **Validated but unused** ("checked; the server's own rule"):
  - JS: `property.report`; behaviour grammar=icd11, aliasProperty, aliasExtension, preferredForLanguage, aliasLiterals, filters (JS cannot open an ICD or NDC file at all, LIB:83-87); designationUses outside RxNorm; lookupName, description and versionAlgorithm on SNOMED.
  - Rust: behaviour description, versionAlgorithm, designationUses; expansionOrder on SCT, LOINC and RxNorm; grammar=snomed (a refusal check only, on main).
- **Present in some files of a system but not others** (V-q):
  - LOINC `mapping`: 2.83 has 15,597 rows, 2.81 and 2.82 have 0. These are CSV and classic builds.
  - LOINC `item_use`: 2.83 has 7 uses including PartName, the others have 6; ids are assigned in a different order.
  - SNOMED identifier schemes: only sct-loinc and sct-test.
  - SNOMED kind-1 items: absent in sct-uk-20230412.
  - sct-uk-20230412 has 1 language relation with 1 row and 1,109 records in total, against 4 language relations and 10.5M records in sct-uk-20261021. It is a cache-v16 reverse load whose content shape differs from other SNOMED files.
  - SNOMED concrete-value literals (REAL): only in files built from releases with concrete domains.

## 2. Strictness

| | JS | Rust |
|---|---|---|
| format / user_version | refused unless `tx-terminology/1` and uv 1; separate messages for v5 and other `tx-terminology/N` (ST:165-180, re-read) | same (F1:46-79) |
| served code_system row | first `served=1` row; none refused (ST:371) | exactly one or refused (F1:980) |
| system URL | refused unless it matches the library type, and only SNOMED CT, LOINC and RxNorm are loadable (LIB:83-87, 1120) | any URL; CPT detected by table names before the format check (ED:530) |
| behaviour.* | unknown key, non-JSON, unknown value refused (ST:137-151) | same (F1:131-218); also grammar=snomed on a non-SCT URL refused (F1:1017, re-read) |
| property.shape | unknown value treated as literal | refused (F1:311) |
| property.filter_ops / report | refused if malformed (ST:425-428) | same (F1:325-348) |
| property.fields | JSON parse error is a raw SyntaxError | parse error refused; unknown field keys/types accepted (F1:349) |
| identifier resolves | — | resolves 1 and 2 in one file refused (F1:1059); a server limitation, not a format rule |
| ix_order | rank/ids length must be concept_count+1 when expansionOrder≠ids (OR:89) | walk (or `reached`) required except for the RxNorm URL (F1:1019, re-read) |
| ix_word format | another value: word index ignored, rebuilt in memory | another value: ignored silently |
| missing ix tables | failure at the first request that reads them | same (I for Rust: `query_row` errors) |

**Silently accepted by both:** unknown meta keys (only the `behaviour.` prefix is closed); unknown tables and extra columns; unknown property role, subject_kind, target_kind, fields types; unknown ix_set kinds, ix_order names, ix_key names; property_member rows naming absent ids; a second subsumption=1 row (the lowest id wins; Rust then disables closure, closure.rs:34). JS also accepts unknown shapes. Rust also accepts unparseable `languages`/`moduleDependencies` and unknown `linkOrder`/`searchTieBreak` values.

**Required-feature mechanism: none.** A file cannot say "a reader that does not know X must refuse". The only closed list is `behaviour.*`, and it applies by key name. A new table, column, ix kind, catalog role or non-behaviour meta key is ignored by an older reader, which then gives a different answer instead of refusing. `linkOrder` and `searchTieBreak` already work this way: a JS reader ignores them.

**Integrity checks: none of the content, in either reader.** No count checks (`concept_count` against rows, `active_count` against kind 2 or against the active prefix), no index-against-fact checks, no `integrity_check`, no digests inside the file. `provenance.sources` holds source SHA-256s, which no reader reads. Rust checks a whole-file SHA-256 when the manifest gives one, cached by (dev, inode, size, mtime, ctime) (manifest.rs:545-636, digest_cache.rs); its cost is not measured. `verify-indexes.js` (JS) and `tx-import reindex` (no digest compare) are offline tools.

Cost at open:
- JS: full read of meta, property, property_member and item_use; two `LIMIT 1` probes; ix_order key scan when the order is stored.
- Rust: the same catalog reads plus `SELECT DISTINCT system,property_id FROM mapping` (MMS 31,837 rows) and two EXISTS probes on resolves. On NDC the probes walk 689,093 identifier rows, which accounts for the 19.2 ms open against about 1 ms elsewhere (FORMAT-COMPAT; derived-structures #20). This is paid again by every pooled reader (readers.rs:107).

At build time:
- Only B validates behaviour, shapes, fhir_type, unions and resolves.
- Only TXI and Python run `integrity_check` and check that stat tables are exactly `[sqlite_stat1]` (W:720-733, PY:159-164).
- All writers check concept count, the active prefix and item id > N (B:561, W:616, PY:129).

## 3. Implicit contracts (relied on, not stated in schema.sql)

| contract | relied on by | evidence | holds in files (V-q) |
|---|---|---|---|
| concept ids exactly 1..N, N = concept_count | both | ST:380-383, EV:719, sct-main-ecl.js:102 (`(id-1)*56`); ED:964, refine.rs:86 | yes, all 31 (min 1, max = count) |
| active concepts exactly 1..active_count | Rust (~30 sites, `id<=active`); JS supplement layers | ED:1100, SE:697, layers.js:127 | yes, 0 violations in 31 files. Stated in NUM:12-17 and README prose, not in schema |
| ancestors numbered before descendants (topological) | no reader found; it gives compact Roaring sets (NUM:15-18) | NUM:7-17 | yes: 0 of 337k active hierarchy links point to a larger id (7 files checked) |
| concept ids are not in code order | — | — | 7k-115k adjacent pairs out of code order per file; readers sort by code where needed (Rust `id_map ORDER BY code`, ED:2474) |
| item ids > N; `<= N` is the concept/item test | both | ST:681,843; F1:752-798 | yes (min item id = N+1 everywhere) |
| hierarchy = lowest-id subsumption=1 row; at most one expected | both | ST:449; F1:399 | one per file where present |
| answer list = first ordered=1 link property | both | ST:470; F1:411 | LOINC only |
| kind-4 set excludes the anchor; kinds 3/4/6/7 use property_id 0 or value 0 | both | CO:223; selection.rs:202 | I (convention of IX/W) |
| kind-5 sets exist for properties probed by value even when filterable=0 (hierarchy, reversed, refinable, TTY, moduleId…); a missing row reads as an empty set | both | ST:272-277; ED:709-743 | not checked per property; LOINC `ancestor` has none (handled specially by Rust FI:968) |
| ix_in holds the hierarchy and every refinable link; ix_by_subject every scheme read by subject. by_target/by_subject flags are not consulted | both | ST:1042; F1 notes §4 | yes for installed files (flags match); a file with flags 0 gives silently empty answers |
| record target NULL means the target value is the last element of `fields` | JS | ST:957 | I |
| positional record fields: MRCM, association `fields[0]` or `$[#-1]`, ICD axis `$[0]`, `$[1]`, `$[4]` | both | sct-native.js:218; EV:563; stored.rs:50-98; postcoordination.rs:293; associations.rs:15 | — |
| field names `effectiveTime` (t) and `moduleId` are special | JS | ST:966-1008 | — |
| ix_order blocks: LE u32, 1,024 per block, contiguous; rank has an entry at index 0 (N+1) | both | OR:76-123; F1:889-945; ED:3153 | — |
| ix_word '' counts: Uint16 per concept | both; **JS reads host-endian (TI:172) and writes host-endian (IX:303); Rust writes LE** | | equal on little-endian hosts only |
| ix_word rules `text-match/1`: fold = lowercase, NFD, strip marks after Latin/Greek/Cyrillic, NFC; words `[\p{L}\p{M}\p{N}]+`; stem per primary subtag | both | TM:46-195; text_search.rs:33-105 | format string does not record **which texts** are indexed (dialect by URL: SNOMED active designations; LOINC display as 'en' + items except RELATEDNAMES2; RxNorm items of SUPPRESS concepts as 'en'; TI:74-93) or the stemmer implementation |
| stems match by equality: a reader's query stem must equal the writer's stored stem | both | TI:188; SE:420-469 | JS `natural` and Rust Snowball differ for de/es/fr/it/nl/no/pt/ru/sv; Rust has no stemmer for fa/id/uk (notes-writers §5). Rust substitutes the stored stem only when the token occurs verbatim |
| Roaring portable format, concept ids only (no item ids) | both | ST:265; bitmap.rs | Rust has its own decoder (cookies 12346/12347) |
| codes matched binary and exact; no case folding; `case_sensitive` ignored | both | ST:607; ED:612 | ICD codes contain lower case (5,374 MMS); LOINC codes upper case. No case-insensitive duplicates in any file (V-q `dup_code_nocase` 0) |
| ASCII-only NOCASE in display/term equality and LOINC part names | both | ST:677; ED:969, ED:619 | — |
| literal filter values case-folded (JS `toLowerCase`, Rust NOCASE on kind-5 values) | both | CO:354; ED:696 | Unicode case differs between the two (I) |
| identifier/external_id INTEGER iff canonical decimal; probes typed the same way | both | ST:66; F1:22-32 | yes. JS `Number()` loses precision above 2^53 (ST:1032); a Rust text-range scan never matches INTEGER rows (SE:745,781) |
| identifier probes must say `resolves > 0` to use the partial index | both | schema comment; F1:1057 | — |
| `item_definition` probe must say `kind=1 AND preferred=1` | both | ST:400; typed.rs:244 | — |
| required secondary indexes (readers create none: query_only) | both | concept_code, item_concept, item_external, item_definition, identifier_code, ix_key_id, ix_word_stem (+ resource_url Rust) | all 8 present in 31 files |
| sqlite_stat1 present, stat4 absent; plans depend on stat1; `+?` binding to keep stat-independent point reads | both | schema header; ST:545; F1:907, ED:714; Rust QPSG ED:516 | yes in 31 files. Contents never validated; JSON1 and FTS5 trigram support required |
| NULL conventions: record.fields NULL = []; item.rank NULL = recompute (JS) or sorts first (Rust, I); link.seq NULL = 0 in some paths and excluded in others; concept.display NULL = '' | JS | ST:509,956; OR:158 | — |
| JSON-in-TEXT shapes | both | see list below | Python writes spaced JSON, readers parse both |

JSON-in-TEXT shapes:
- `fields` `[{name,type,target?}]`
- `filter_ops` `[op]`
- `record.fields` array (in c/n fields a number is a node id, a string a foreign code)
- `displayContexts` `{relations:[code], preferred, use}`
- `moduleDependencies` `[[m,dep,sET,tET]]`
- `languages` `[tag]`
- `titles` `{lang:title}`
- `derived-by-importer` `[{table,name}]`
- behaviour values

Hard-coded names that both readers depend on, so the catalog is not self-describing:
- RxNorm: `SUPPRESS`, `TTY` (value `SY`), `SAB`, `STY`, `AUI:`/`CUI:`, `RELA@REL`.
- LOINC: `STATUS`, `CLASSTYPE`, `Answer`, `answers-for`, `ancestor`, `Copyright`, `ORDER_OBS`, `RELATEDNAMES2`, LOINC use names.
- SNOMED: `moduleId`, `definitionStatusId`, `effectiveTime`, SCTIDs 116680003, 900000000000003001/013009/548007/074008/534007, scheme 30051010000102 to LOINC.
- ICD: `postcoordinationAxis`/`Root`, uses `indexTerm|inclusion|fullySpecifiedName`.

## 4. Where servers decide by system URL

### 4a. Rust: `capability` checks at task200-parity-profile

117 lines in 23 groups (notes-capability.md has every row). Keys marked present were queried in the installed files.

| group (lines) | systems | already answered by file content? |
|---|---|---|
| has-postcoordination (14), has-ecl (8), has-normal-form (4) | SCT | yes: `behaviour.grammar` (23 SCT), `code_system.compositional` (SCT, MMS, ICF), `ix_key normalForm` (SCT only). 15 of these were converted on the branch |
| sct-version-uri (7) | SCT | yes: `meta.edition` + version URI form. Arrives before an edition is chosen, so it is FHIR URL convention |
| language-refsets (7) | SCT | yes: `property.role='language'` (SCT only); the `system==SCT` test is redundant on the installed files |
| has-refsets (1), sct-description-types (2) | SCT | yes: record rows with role NULL + ix_set kind 7; `item_use` codes |
| loinc-ancestor-filter (2), inverse-filter (1) | LOINC | yes: `parent.closure_from -> ancestor`; `inverse_of` (ICD `child` also has inverse_of but filterable=0) |
| loinc-language-display (1) | LOINC | yes: `default_language` + `meta.languages`; a generic rule must exempt `role='language'` files |
| no-hierarchy (4), walk-layout (1), rxnorm-rel-union (1) | RxNorm, SCT | yes: no subsumption row and no walk; `ix_order active` present or absent; union + property_member. NDC has the same no-hierarchy facts, so a data switch changes NDC answers |
| sct-implicit-maps (3) | SCT | partly: association refsets are records; missing **which refsets are maps and their equivalence** (one catalog value per refset) |
| sct-identifier-maps (4) | SCT | partly: schemes are identifier rows; missing **the code system of a scheme** (`30051010000102` -> `http://loinc.org`) |
| loinc-related-names (6) | LOINC | no: needs "use RELATEDNAMES2 is a property, not a designation" (a use-level flag, or literal rows instead of items) |
| loinc-status (3) | LOINC | no: needs "STATUS is the status property" (catalog role or uri `#status`) |
| loinc-copyright (1) | LOINC | no: needs the derived `LOINC`/`3rdParty` value as a stored literal or a derived-filter definition |
| version-ordering (1) | RxNorm | partly: `versionAlgorithm="date"`; missing **the date layout** (MMDDYYYY) |
| omop-provider (1) | OMOP | no: `behaviour.filters` cannot express "domain = X means domain-id = X and standard-concept = S"; no OMOP file to check |
| implicit-valuesets (4) | LOINC, SCT | URL conventions from the specs, resolved before an edition is chosen; best left as URL checks |
| cpt-provider (26), cpt-modifiers (2) | CPT | not a tx-terminology file (separate database); the edition kind answers it |
| icf-qualifiers (13) | `hl7.org/fhir/sid/icf` (procedural) | not a tx-terminology file; unrelated to the ICD-11 ICF file |

Totals: about 61 lines are answered by existing content, about 21 need one new fact, and 41 are not about files. The 41 `other` lines are mostly `named-fast-path` (18 lines; performance paths limited to three systems, no fact needed). On main there are about 220 system comparisons in `src/edition` and about 69 in `src/catalog*` (notes-rust-reader §5).

### 4b. JS reader

The dialect is selected from `code_system.uri` (DI:360-365), and the library loads only three URLs (LIB:83-87).

| site | decides | file fact that could replace it |
|---|---|---|
| index.js:23 | SNOMED provider class | already `behaviour.grammar` |
| DI:30-169 | LOINC filter vocabulary and special forms (ancestor = descendants, copyright = has-property, NotStated, LIST) | `behaviour.filters` (exists, unused by JS) + filter_ops; special forms not expressible |
| DI:173-235 | RxNorm ops, CUI:/AUI: prefixes, live domain = kind 6 SUPPRESS | filter_ops (used); a stored "live/selectable" set |
| DI:243-356, snomed.js, CO:517-837 | SNOMED ops, ECL, SCTID constants, dialect aliases, history profiles | grammar=snomed + catalog roles for constants |
| PV:108 | count=0 ignores excludeInactive (LOINC, RxNorm) | a behaviour key |
| PV:111,564,595 | RxNorm has no subsumption | already: no subsumption row |
| PV:200,437-449 | status from STATUS literal (LOINC) or SUPPRESS (RxNorm) | a status role on a property |
| PV:256-263,474-506,1294-1306 | RELATEDNAMES2 not a designation; display/designation shaping per dialect | item_use flag; item.rank (NULL for LOINC/RxNorm today) |
| PV:527-541,1229 | roots and iterator order per dialect | ix_order / behaviour |
| PV:624-830 | $lookup property set and order per dialect | property.report (validated, unused) + an order column |
| PV:1310-1335,1421-1483 | LOINC implicit ValueSets and ConceptMaps (`LOINC_MAPS`) | `resource` table (never read) or a maps key |
| PV:1385-1392 | RxNorm totalCount = SUPPRESS set size | stored count or set |
| TI:74-127; ST:354-363 | which texts are searched and how they rank | the ix_word build rules; ranking stays code |

## 5. Derived data kept outside the file

Rust costs are from `docs/derived-structures.md` (row numbers), via notes-rust-reader §6.

| server | structure | when | cost | could be an ix_* table written by the index builder |
|---|---|---|---|---|
| Rust | T1/Config/Catalog at every open, per pooled reader | open | 0.6-2.1 ms; NDC 19.6 ms (#20) | the two scans could be meta facts (resolve kinds present; map systems/properties) |
| Rust | decoded rank | first use | 0.3-1.4 ms, 1-4 MiB (#6) | already ix_order rank |
| Rust | whole walk (children in id order) | first use | SCT 68 ms / 1.46 MiB; LOINC 24 ms (#9) | yes: another ix_order name |
| Rust | RxNorm name postings | start-up thread | 1,178 ms, 18 MiB (#2) | yes: ix_word for RxNorm over display + English atoms (today's RxNorm ix_word has a different scope) |
| Rust | LOINC search names per language | first use | en 360 ms / 2.7 MiB; de 321 ms (#5) | yes: (lang, concept, item) table |
| Rust | SCT folded non-ASCII names | first use | 220 ms, 0.19 MiB (#10) | yes: folded words in ix_word |
| Rust | alias owners (NDC) | first use | 474 ms, 2.6 MiB (#8) | yes: an ix_order-style array |
| Rust | map targets (full mapping scan) | first use | LOINC 8 ms, 2.1 MiB (#11) | yes: index on mapping(system, code) |
| Rust | identifier-scheme modules | first use | ≤41 ms (#12) | yes: a meta key |
| Rust | RxNorm live/searchable bitmaps | per reader | 0.1/0.5 ms (#13, #14) | yes: one ix_set row each |
| Rust | LinkCsr ECL graph (active refinable links) | first refinement with ≥512 candidates | **not documented** (test prints only, refine.rs:1786) | possible: packed by-subject adjacency; unmeasured |
| Rust | DisplayTexts (pool LRU 256 MiB) | first use | Intl en +72 MB, 438 ms (#15) | yes: per-language packed texts |
| Rust | native filter sets, id maps, request memos | per request | #16-19 | no (request-dependent) |
| Rust | file digests | open | not measured (#21) | no |
| Rust | constants duplicating file data: LOINC_MAPS (ED:441), OMOP_MAPS, IDENTIFIER_SCHEMES | code | — | meta keys / catalog columns |
| JS | meta/catalog/item_use maps | open | small | already file data |
| JS | order arrays, hierarchy order | first use | 4 B/concept/array | already ix_order |
| JS | WordIndex ('' counts) | first search | 2 B/concept/lang | already ix_word |
| JS | MemoryTextIndex (full word index) when ix_word is absent or of another format | first search | not documented | yes: ix_word |
| JS | SNOMED search languages | first use | 0.1-0.3 s without '' rows (TI:474) | already '' rows |
| JS | RxNorm searchable set (SUPPRESS ∩ TTY≠SY), live count | first use | — | yes: ix_set row / stored count |
| JS | MRCM domains/ranges parsed from records | first expression check | — | yes, or typed record fields |
| JS | association-history index (target -> sources) | **every evaluation** | whole refset scan each time | yes: by-target index on record.target_id |
| JS | main-ECL memo (identifier table, concrete values) | per call | whole identifier table | identifiers already in ix_by_subject; concrete values could be an ix |
| JS | supplement layers | per supplement, LRU | ~120-360 B/concept | n/a (FORMAT-COMPAT overlay proposal) |

Edition sidecars (`.fssc`) were removed (derived-structures #1). FORMAT-COMPAT.md:15 still links to a README section that no longer exists (V-c by sub-audit).

## 6. Differences between writers for the same system

Each source format has a single writer. The comparisons below are between writers that read different sources of the same release (notes-writers §5; V-c unless marked).

| system | difference | effect on answers |
|---|---|---|
| SNOMED | `item.preferred`: RF2 importer always uses US English (RF2:30); cache importer and TXI use the edition's first display refset (CACHE:214, snomed.rs:1717) | national editions built from RF2 mark different preferred terms |
| SNOMED | `displayContexts` US-English fallback only in RF2 (RF2:47,144) | item.rank and display for editions without listed display refsets |
| SNOMED | default_language: RF2 rule vs cache slot rule; TXI reimplements the slot rule | word-index language for NULL-language items (I: v21 caches may diverge) |
| SNOMED | TXI-only `descModuleId`/`descEffectiveTime` rows (YYYYMMDD, unlike ISO concept effectiveTime) | Rust answers ECL `{{ D moduleId/effectiveTime }}` only on TXI files; refused on all 31 installed files |
| SNOMED | property id order: TXI matches the JS cache importer, not RF2 (RF2 row order differs) | ids only (file-local anyway) |
| SNOMED | RF2 vs cache: relationship seq and item arrival order, refset field names (header vs cache names or `fieldN`) | ix_in child order ("release order"); `fields` names differ, and JS treats names `effectiveTime`/`moduleId` specially |
| SNOMED | normal forms: JS `buildNormalForms` vs TXI reimplementation; never byte-compared | possible ix_key differences (I) |
| SNOMED | `item.rank`: JS gives all-2 if the Preferred concept is missing (B:384); TXI still ranks | display order edge |
| LOINC | CSV (2.83) vs classic (2.81, 2.82): Answer seq SequenceNumber vs list position; STATUS on all terms vs StatusKey≠0; ancestor from PATH_TO_ROOT vs Closure; maps only from CSV (V-q: 15,597 vs 0); PartName use only CSV (V-q) | lookup properties, maps, answer order differ by source |
| LOINC | TXI item ids in DescriptionKey order; TXI writes `walk.reached`, `linkOrder=seq`; JS neither | Rust $lookup link order on TXI files only |
| LOINC | duplicate classic codes: JS keeps the last, TXI the first | rank/walk edge |
| RxNorm | atom relationships: JS off by default, TXI **on** (main.rs:211, lib.rs:95) | `REL/RELA = AUI:` answers on TXI files, 422 on JS default builds |
| RxNorm | atom-row test: JS STYPE=AUI vs TXI RXAUI present; `RELA@REL` creation order | possibly different row sets (I); property ids differ |
| RxNorm | TXI item ids in source row order | ids only |
| ICD/NDC/OMOP | Python vs TXI: ICD literal values raw SQL type (Py) vs stringified (TXI); NDC REAL `1.0` vs `1`; NULL seq crash (Py) vs 0 (TXI); TXI-only `linkOrder`/`searchTieBreak`; ix_* by JS IX (Py) vs W (TXI) | literal type and value text, tie order |
| all | stemmer: JS `natural` (15 languages) vs TXI Snowball for 9 languages, none for fa/id/uk | stored `ix_word.stem` differs; cross-read stem matches can be missed |
| all | ix_word bitmaps run-optimised in W, not in IX; ix_set encoders differ | bytes only (sets equal, I) |
| all | kind-5 grouping: JS merges 1 and 1.0; TXI keeps Int/Real/Text distinct | edge |
| all | JSON text formatting (Python spaces, escaping); provenance key sets differ; `derived-by-importer` order differs | none for readers |
| all | validation: only B checks behaviour/shape/fhir_type/resolves | OMOP `fhir_type='date'` written by TXI/PY, which B would reject |

`compare.rs` (TXI) does not compare ix_set/ix_word/ix_in/ix_key contents, item.rank, link.seq or most catalog flags. Its provenance filter matches bare names, so every `provenance.*` key shows as changed (compare.rs:371-375). No list of known JS-vs-TXI differences exists.

## 7. Candidates

Each entry names the evidence row it rests on.

**To remove:**
- `node_extra`: no writer, no reader (1a, 1b).
- `property.target_kind`, `property.n_rows`: no reader (1e).
- `property.by_subject`, and `by_target` as a reader contract: no reader consults them to decide what ix_in / ix_by_subject hold (1e, section 3). Either make them binding or drop them.
- `code_system.release_date`, `.description`, `.hierarchy_meaning`, `.case_sensitive`: no reader uses them (1b). Keep them only if CodeSystem metadata should come from the file.
- ix_order `hier_start`/`hier`: in no installed file (1f).
- `derived-by-importer` as a meta key read by nobody: only IX's rebuild uses it (1c).
- `ix.ix_key.normalForm.stats`: informational only (1c).

**To add:**
- A required-features list in meta (for example `requires`: names a reader must know or refuse). Today any non-behaviour addition (`linkOrder`, `searchTieBreak`, TXI catalog rows, a new ix kind) is silently ignored (section 2).
- Per-file integrity facts a reader can check cheaply: row counts against `concept_count`/`active_count`, a facts digest (section 2).
- `ix.ix_word` content scope and stemmer identity: the format string does not say which texts are indexed or which stemmer was used (section 3, section 6 stemmer row).
- The single facts listed in 4a:
  - scheme -> code system
  - association refset -> equivalence
  - RELATEDNAMES2 is a property
  - status property
  - copyright derived value
  - version date layout
  - OMOP domain filter definition
- Promote `linkOrder` and `searchTieBreak` into the schema and both readers, or drop them (1c).
- An explicit "walk required / not available" fact to replace Rust's RxNorm URL exemption (1f, F1:1019).
- Meta facts for Rust's open-time scans (resolve kinds present, map systems), and an index on `mapping(system, code)` (section 5).
- Word index for ICD and NDC (1a: no ix_word in those 4 files).

**To tighten:**
- Behaviour keys whose meaning differs by reader: grammar (JS uses it for SNOMED, Rust uses the URL on main); expansionOrder (Rust ignores it for 3 systems); description, versionAlgorithm and designationUses (Rust validated-but-unused); report (JS validated-but-unused) (1d, 1e). The "both refuse unknown keys, so they cannot drift" rule in FORMAT-COMPAT does not hold for meaning.
- State in the schema:
  - ids dense 1..N with actives first
  - items > N
  - kind-4 anchor excluded
  - kind-5 exceptions (closure sources; properties probed by value)
  - record target-last-field convention
  - '' counts row endianness (JS host order vs TXI LE)
  - required indexes and stat1
  (section 3)
- Unify unknown-shape handling (JS: literal; Rust: refuse) (section 2).
- Validate in TXI and Python what B validates (behaviour values, fhir_type including OMOP `date`, unions, resolves) (section 6).
- Mixed INTEGER/TEXT in `identifier.value` and `literal.value`: Rust text-range scans miss INTEGER values, and JS loses precision above 2^53 (1b, section 3).
- One stemmer definition per language for `text-match/1`, or stems excluded from the contract (section 6).
- `item.active=0` designations: the README says they remain designations, while Rust expansion/search drops them (1b, marked I).
