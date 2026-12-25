# ICD-11 editions in tx-terminology/1

One file per WHO system, in the shared format `tx-terminology/1` ([FORMAT-COMPAT.md](../FORMAT-COMPAT.md)): `icd11-mms-2026-01-t1.db`, `icd11-icf-2026-01-t1.db`, `icd11-foundation-2026-01-t1.db` in `../.agent-scratch/fhirsmith-next/editions-t1/`. MMS and ICF cannot share a file: 95 entity ids occur in both with different short codes.

## Where the WHO data goes

| WHO data | Home | Notes |
|---|---|---|
| entity id (MMS, ICF); entity URI (Foundation) | `concept.code` | the suite's canonical code; the MMS/ICF URI is not a code |
| short code (MMS, ICF) | `identifier` property `shortCode`, `resolves = 1`; also literal `classificationCode` | an alias: accepted as a code and answered with `concept.code`; read by subject through `ix_by_subject`. 17 MMS short codes are all digits and are stored as INTEGER, as the format types identifier values |
| title (each language) | item kind 0, no use, `preferred = 1`; the English title is `concept.display` | |
| index term, inclusion, fully specified name, long definition, coding note, diagnostic criteria | item kind 0 with `item_use` (system `http://id.who.int/icd/schema`, code = WHO kind, no display) | |
| definition (en, es, fr) | item kind 1, no use, `preferred = 1`, one per language | not a designation (a kind 1 item is one only with a use); `$lookup` shows the English one |
| class kind, selectable, residual, block id, code range, browser URL, entity id | literals `classKind`, `notSelectable` (only when true, never in the Foundation), `residual`, `blockId`, `codeRange`, `browserUrl`, `code` | all filterable |
| parents | link `parent` (`subsumption = 1`, `by_target = 1`, `seq` = WHO sibling order); catalog row `child` with `inverse_of` = parent | descendants and leaves are `ix_set` sets built by the JS index builder |
| linearization order | concept ids (MMS and ICF in preorder from `lft`; the Foundation depth-first in WHO child order, a concept after the last of its parents) and `ix_order` `walk` | derived-by-importer |
| `source_uri` | `mapping` row (system `http://id.who.int/icd/entity`, code = the URI, display = the Foundation title, relationship `relatedto`, property `source`) | `$lookup` reports it as the `source` Coding property |
| post-coordination axes (`pc_scale`) | record relation `postcoordinationAxis`: subject = stem, seq = the axis's order, fields `[axis, axisCode, required, allowMultiple, valueSet]` | 23,041 rows on MMS, 2,313 on ICF |
| axis roots (`pc_scale_entity`) | record relation `postcoordinationRoot`: subject = stem, seq = order within the stem, target = root, fields `[axisSeq]` | every root is a concept of its file (140,261 MMS, 18,669 ICF); a root that was not would keep its code in fields |
| scale ValueSets | derived from the axis and root records (`src/edition/stored.rs`), as upstream `buildKnownValueSet` | not stored; all 23,041 MMS and 2,313 ICF equal the stored copies of the earlier files (`format1/round2/scripts/check_scales.py`) |
| system titles per language | meta `titles` | |

Behaviour settings ([FORMAT-COMPAT.md](../FORMAT-COMPAT.md#behaviour-settings)):

- all three: `lookupName` = `"title"` (`$lookup` name: the title in the requested language, from meta `titles`), `preferredForLanguage` = `true` (a title, preferred and without a use, is reported as `preferredForLanguage` in its language; other designations keep their WHO use), `aliasExtension` = `http://id.who.int/icd/schema/extension/classificationCode` (a Coding extension restating the alias form; `$validate-code` checks it).
- MMS and ICF: `grammar` = `"icd11"` (postcoordinated expressions; an expansion of the whole system is not closed; `code_system.compositional` = 1), `aliasProperty` = `"classificationCode"` (`$validate-code` of a canonical code also returns the short code).
- Catalog `report`: `named` on `child`, `browserUrl`, `residual` (`$lookup` returns them only when asked); `always` on `classificationCode` in MMS and ICF (every expansion row carries it).
- `code_system.resource`: `id` `x-icd11-mms` / `x-icd11-icf` / `x-icd11-foundation`, `name` `ICD-11 MMS` / `ICD-11 ICF` / `ICD-11 Foundation` (FHIRsmith's factory names); `code_system.name` is `ICD11MMS` and so on.

## Converter

```sh
NODE=$HOME/.nvm/versions/node/v24.16.0/bin/node python3 -I tools/convert_icd11_editions.py \
  ../.agent-scratch/chaos-data/src/icd11-2026-01-b.db ../.agent-scratch/fhirsmith-next/editions-t1 \
  --js ../.agent-scratch/engine-pr-fixes/cut-spike --suffix=-t1
```

It reads the WHO importer database read-only, writes the fact tables through `tools/tx_terminology.py`, and builds the index tables with the JS index builder of the `--js` checkout (`indexes.js`: sets, `ix_in`, `ix_by_subject`, FTS tables, ANALYZE with sqlite_stat1 only), then VACUUMs and checks the file. Source `icd11-2026-01-b.db` (SHA-256 `4206b40c…3a4c`); about 30 s for all three.

| File | Bytes | Concepts | Items | Links | Literals | Short codes | Maps | Axes | Axis roots |
|---|---|---|---|---|---|---|---|---|---|
| `icd11-mms-2026-01-t1.db` | 186,691,584 | 37,211 | 550,007 | 37,183 | 155,822 | 35,692 | 31,837 | 23,041 | 140,261 |
| `icd11-icf-2026-01-t1.db` | 6,459,392 | 1,665 | 15,027 | 1,663 | 7,314 | 1,587 | 1,158 | 2,313 | 18,669 |
| `icd11-foundation-2026-01-t1.db` | 186,601,472 | 71,565 | 282,148 | 79,647 | 143,130 | 0 | 0 | 0 | 0 |

The MMS file is 179 MiB against 225 MiB in the earlier format (the scale ValueSets are no longer stored); the Foundation 178 MiB against 141 MiB (a `ix_set` property = value set for each distinct literal value, as every literal property is filterable).

## Reader

There is no ICD-11 provider. `src/edition/postcoordination.rs` is the one ICD-specific module, a port of upstream `tx/cs/icd11-expressions.js` and the expression parts of `cs-icd11.js`, used for a file with meta `grammar` = `"icd11"`:

- Parse: split at `&` and `/` (the `/` of a residual id such as `1363559646/other` is part of the id); a token that does not resolve may be an ICF dot form (`d5409.qp3`: the longest prefix that resolves, then `.` qualifiers). Spaces, empty parts or an unknown part: not an expression.
- Bind: qualifiers to the axes of the code they follow (`postcoordinationAxis` records of the stem; a value is on an axis when it is a root of it or below one, `postcoordinationRoot`). A qualifier on no axis is a 400 `code-invalid` with `ICD11_PC_VALUE_NOT_ON_AXIS` (or `ICD11_PC_NO_AXES`).
- Normal form, `classificationCode` with short codes, display (one designation, `preferredForLanguage`, labelled with the language its text is in: the parts' stored displays, in the display designation's language, `code_system.default_language`; a `$lookup` asking for `es` is answered in `en` with the warning that there is no `es` display, as upstream main and the JS branch since 61a8b4c6), `stem` and `postcoordination` lookup properties (axis parts with `_metadata` appear with `post-coordination-metadata=true`), `ICD11_PC_REQUIRED_AXIS_EMPTY` and `ICD11_PC_AXIS_NOT_MULTIPLE` warnings, membership (an expression is in an include of the whole system and in no filtered include), `$translate` normal forms.

Everything else (lookup, paging, hierarchy, filters, text search, aliases) is the generic reader.

## Checks

- Requests generated from each file (`tools/format1_compare.py requests`: lookups, validation, subsumption, hierarchy, filters, text, aliases including the all-digit ones, extension checks, lookups in es/fr/zh/ar, named properties, `source.details`, scale ValueSet reads and expansions, expressions): MMS 975, ICF 810, Foundation 603 answers, each identical between the v5 binary on the earlier files and this server on these files.
- Official `icd-11` suite (validator 7.0.6, R4 and R5): 134 of 134 pass on R4 and on R5, the same per-test results as the baseline `runs/coord/official-coord83`; the whole official run with every edition in the new format equals the baseline test for test (NDC's 55 cases pass too).
- `tests/editions.rs` `icd11_*` tests (ignored; they read `editions-t1/` or `FHIRSMITH_ICD11_DIR`).
