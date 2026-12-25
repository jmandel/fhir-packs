# ICD-11 official suite: failing cases sorted by cause (AGENDA task 69, step a)

Read-only investigation, 2026-11-20. No source code was changed and nothing was committed.

## Inputs

- Baseline: `runs/task421/official-new-full/official-r{4,5}` (FHIRsmith Next, runner 7.0.5, tests `fhir-tx-ecosystem-ig` 3f6d0dc).
- Data: `chaos-data/src/icd11-2026-01-b.db` (opened read-only).
- Upstream reference: `js-quirks-1118/baseline-main/tx/cs/cs-icd11.js`. The suite's own notes are in `txig/tests/icd-11/doco.txt`.
- Diagnostic re-runs made for this report, all on the same binary (`official-new-full/server`, manifest copied with a new port):
  - `replay-r4/`: each icd-11 request sent straight to the server, with `post-coordination-metadata` removed (`replay.py`).
  - `v1-r4`, `v1-r5`: the official runner pointed at a local proxy (`proxy.py`, level 1). The proxy removes `post-coordination-metadata` from requests and rewrites the lookup `name` `ICD-11 MMS` to `ICD11MMS`. Result: 26 pass, 104 fail, 4 runner errors, on both R4 and R5.
  - `v2-r4`: level 1, plus the proxy adds the WHO postcoordination-scale ValueSet as a `tx-resource`. It builds that ValueSet from `pc_scale` the way upstream `buildKnownValueSet` does. Result: 32 pass.
  - `v3-r4`: level 2, plus the proxy adds `parent` and `child` to MMS `$lookup` responses from `concept_parent`, and adds a `classificationCode` output to POSTed `$validate-code` responses. Result: 42 pass.
  - `v1-4xx`: the four two-outcome cases, run through the runner's `--published-4xx-only` branch.

  The proxy only simulates fixes so that the next layer of differences becomes visible. It does not fix anything. The server and proxy have been stopped, and no process from this task is still running.

## Totals

- **icd-11 suite (134 cases):** 18 pass and 116 do not, identical on R4 and R5. The 116 are 112 comparison failures plus 4 runner exceptions: `expand-adhoc-enum-uri`, `expand-adhoc-isa-uri`, `expand-adhoc-bad-code` and `expand-pcs-uri-form`. All four declare two allowed outcomes (`response:200` and `response:4xx`). Runner 7.0.5 throws a NullPointerException on that form; the suite declares runner 7.0.6.
- **`icf` suite (70 cases, mode `icf`):** passes 70 of 70 on R4 and R5. It tests `http://hl7.org/fhir/sid/icf` version 2001a, which the procedural provider serves (`src/procedural.rs`). It does not use the WHO database. The WHO ICF linearization `http://id.who.int/icd/release/11/icf` appears only in the icd-11 suite (category D below).

## 1. Cause table

Every failing case has exactly one primary cause. R4 and R5 have the same failing set and the same causes, so only one count is given. "Verified" means the case passed in a proxy run once that cause was simulated away. Otherwise the cause is read from the response diff.

| Cat | Primary cause | n | Cases |
|---|---|---|---|
| A | `$lookup` rejects the `post-coordination-metadata` parameter with 422 not-supported. The lookup `name` is `ICD-11 MMS`, but the suite expects `ICD11MMS` or the full title. Verified: all 8 pass in v1. | 8 | lookup-mms-grouper, lookup-mms-no-code, lookup-mms-fr, lookup-bad-code, lookup-mms-zxx, lookup-mms-es, lookup-mms-foundation-only, lookup-mms-pc-scales-no-metadata (this one failed on `name` alone) |
| B | MMS post-coordinated expressions: parse, bind to axes, normal form, display, axis errors. All return 422 "post-coordinated expression validation is unsupported". | 41 | lookup: lookup-pc-simple, -breast, -breast-no-metadata, -id-form, -residual-id, -cluster, -cluster-properties, -cluster-medication, -injury-fall, -injury-fall-no-metadata, -retinopathy, -pneumonia-cluster, -pneumonia-cluster-no-metadata, -repeated-value, -nondisjoint, -invalid-axis, -other (17). cs-validate: cs-validate-coding-cc-pc, cs-validate-pc, -pc-injury-fall, -pc-retinopathy, -pc-pneumonia-cluster, -pc-required-axis-empty, -nf-normal, -nf-qualifier-order, -nf-same-axis, -nf-member-order, -nf-member-qualifiers, -nf-binding-a, -nf-binding-b, -nf-duplicate-qualifier, -nf-duplicate-member, -nf-not-duplicate, -nf-syntax-kept, -nf-axis-not-multiple, -nf-short-codes (19). Also vs-validate-coding-cc-pc (1), and translate-ciel1, -ciel1a, -ciel3b, -ciel4 (4). |
| C | A full entity URI (`http://id.who.int/icd/release/11/mms/257068234`) contains `/`. `check_expression` therefore takes it for an expression and answers 422 `not-supported`. The suite wants the unknown-code error (`invalid-code`, or `code-invalid` in expansions). | 7 | lookup-mms-uri, lookup-pc-uri-form, cs-validate-uri, vs-validate-adhoc-uri, expand-adhoc-enum-uri\*, expand-adhoc-isa-uri\*, expand-pcs-uri-form\* (\* also blocked by the runner exception; the 4xx branch fails only on `code-invalid` vs `not-supported`) |
| D | The ICF linearization `http://id.who.int/icd/release/11/icf` 2026-01 is not served ("Unknown code system or edition"). | 8 | lookup-icf-code, lookup-icf-pc, lookup-icf-pc-old, lookup-icf-source, cs-validate-coding-cc-icf, vs-validate-coding-cc-icf, cs-validate-nf-icf-dot, expand-icf-total |
| E | The Foundation `http://id.who.int/icd/entity` 2026-01 is not served. | 7 | lookup-foundation, lookup-foundation-multi-parent, lookup-foundation-bare, lookup-foundation-residual, cs-validate-coding-cc-foundation, vs-validate-coding-cc-foundation, expand-foundation-total |
| E2 | TerminologyCapabilities lists only MMS. The suite wants entity, icf and mms. The expansion parameter list is already complete. | 1 | term-caps |
| F | `$lookup` has no `parent` or `child` property. Verified: all 8 pass in v3. | 8 | parent: lookup-mms-code, -id, -residual, -window, -deepest, -residual-unspecified. child (and parent): lookup-mms-chapter-x, lookup-mms-large-parent |
| G | An is-a expansion comes back flat. The suite wants it nested (XN7N1 with its 3 children inside it). | 2 | expand-adhoc-isa, expand-adhoc-isa-id |
| H | Short code and entity id are not treated as the same code inside a value-set compose. Enumerated short codes are echoed into `contains.code`, where the entity id is wanted. A code is also judged "not in value set" when the value set lists the other form. | 4 | expand-inline-vs, expand-adhoc-enum, vs-validate-adhoc, vs-validate-adhoc-id |
| I | `$validate-code` does not return the `classificationCode` output parameter when the code is an entity id. Verified for the two POSTed cases (v3); the two GET cases show the same one-parameter diff. | 4 | cs-validate-coding-cc-good, vs-validate-coding-cc-good (verified), cs-validate-display-case, cs-validate-id |
| J | The `classificationCode` extension on a Coding is not checked. Wrong value, extension on a code with no short code, and extension on a short code are all accepted (`result=true`). | 6 | cs-validate-coding-cc-wrong, -no-short, -short, and vs-validate-coding-cc-wrong, -no-short, -short |
| K | Postcoordination axis metadata of a plain concept (`pc_scale`) is never emitted. That means no `postcoordination` properties, and no required-axis-empty warning. | 3 | lookup-mms-pc-scales, lookup-mms-pc-scales-required, cs-validate-required-axis-empty |
| L | The server-defined postcoordination-scale ValueSets (`…/mms/{id}/postcoordinationScale/{axis}`) cannot be resolved. Verified: with the ValueSet supplied (v2), expand-pcs, -count, -offset, -fr, vs-validate-in and vs-validate-out pass. | 8 | expand-pcs, expand-pcs-count, expand-pcs-offset, expand-pcs-fr, vs-validate-in, vs-validate-out, expand-pcs-filter, expand-pcs-filter-code |
| M | Generic error shapes, not specific to ICD. | 4 | lookup-bad-system, lookup-bad-version (no `details.coding` tx-issue-type `not-found` on a `$lookup` unknown-system error); lookup-bad-language (an unknown `displayLanguage=zz` should be a 4xx `invalid-display`, but we return 200 with a warning); expand-bad-url (our OperationOutcome carries a message-id extension `Unable_to_resolve_value_Set_`, which the fixture does not allow) |
| N | Designations with WHO use codes, per-language `preferredForLanguage`, and `definition`. | 1 | lookup-mms-text |
| O | `source` property (a Coding to the Foundation entity; with `source.details`, the Foundation entity's definition, parents and designations nested inside it). | 2 | lookup-mms-source, lookup-mms-source-details |
| P | Whole-MMS expansion with `count=0` reports no `total`. The suite wants the unclosed marker and `total` 37211. | 1 | expand-mms-total |
| Q | The runner cannot run a two-outcome case. Our raw response matches the 200 branch: empty expansion, warning `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE`, and the expansion-issue reference is present in the raw body. | 1 | expand-adhoc-bad-code |
| | **Total** | **116** | |

Check: `categories.py` assigns 116 names, one category each. It matches the failing set in both `test-results.json` files exactly: nothing unassigned, nothing extra.

### Secondary causes (would still fail after the primary is fixed)

- **Every lookup case.** Each needs A: all lookup requests except the `*-no-metadata` ones send `post-coordination-metadata=true`, and every lookup response is checked for `name`.
- **B, lookups.** They also need the `stem` and nested `postcoordination` properties (K's shape, plus `value` Codings and nested member entries), the `classificationCode` short-code form of the expression, and the bracketed display.
- **B, validate.** The validate cases also need I (`classificationCode` output, the short form of the normal form). The `-nf-*` cases need `normalized-code` and `CODE_NOT_IN_NORMAL_FORM`. `-pc-required-axis-empty` and others need the `ICD11_PC_REQUIRED_AXIS_EMPTY` warning.
- **B, translate.** translate-ciel1 and -ciel1a need `normalized-concept`, which means a normal form for an expression target. translate-ciel3b needs the short-code input normalised before map lookup. translate-ciel4 needs an `error` for a target that is not a valid expression, with the match still returned.
- **C.** lookup-pc-uri-form also needs the B parser to reject URI-form members once expressions are supported.
- **D.** lookup-icf-pc and cs-validate-nf-icf-dot need ICF expressions (B, with `.` kept as `.`). lookup-icf-pc-old needs the old `d5409.3` syntax rejected as an unknown code. lookup-icf-source needs O. cs- and vs-validate-coding-cc-icf need I.
- **E.** lookup-foundation and lookup-foundation-multi-parent need F, and the Foundation keeps the entity URI as its code. cs- and vs-validate-coding-cc-foundation need J: the extension is an error on any system other than MMS or ICF. lookup-foundation-bare and lookup-foundation-residual need the bare id rejected with the same shape as lookup-bad-code (that shape already passes in v1).
- **I.** cs-validate-coding-cc-good needs J to accept the correct extension. It passed in v3 with only the output added, so the extension is currently ignored harmlessly.
- **J.** The -wrong case also needs I.
- **K.** cs-validate-required-axis-empty also needs I. lookup-mms-pc-scales and -required need A.
- **L.** expand-pcs-filter needs text search; the reader returns 422 "ICD-11 MMS text search is unsupported". expand-pcs-filter-code needs the text filter to match the start of a short code (`XN8` matches XN8P1 and XN8KD), and the fixture echoes the filter parameter lowercased (`xn8`).
- **N and O.** Both need A.

## 2. One example per category (request, expected, ours; trimmed)

The "ours" lines come from the v1 proxy run unless stated otherwise. "Baseline" means the real run, without the proxy.

**A (lookup-mms-grouper).** `$lookup system=mms code=01 property=code,classificationCode post-coordination-metadata=true`.
Expected: `name=$choice:ICD11MMS|ICD-11 for Mortality and Morbidity Statistics$`, `abstract=true`, `property code=1435254666`, `classificationCode=01`, `notSelectable=true`.
Baseline: 422 "Unsupported parameter 'post-coordination-metadata' for CodeSystem/$lookup". Without the parameter, everything matches except `name=ICD-11 MMS`.

**B (lookup-pc-simple).** `$lookup code=1A00&XN8P1`.
Expected: `code=1A00&XN8P1`, `display=Cholera [Vibrio cholerae O1, biovar cholerae]`, `property code=257068234&194483911`, `classificationCode=1A00&XN8P1`, `stem` (Coding 257068234 Cholera), and two `postcoordination` properties. Each of those has subproperties `axis` (Coding, `http://id.who.int/icd/schema#infectiousAgent`), `required=false`, `allowMultipleValues` (Coding AllowAlways), `valueSet` (string) and, on the infectiousAgent axis, `value` (Coding 194483911).
Ours: 422 not-supported "ICD-11 MMS post-coordinated expression validation is unsupported".

**C (lookup-mms-uri).** `$lookup code=http://id.who.int/icd/release/11/mms/257068234`.
Expected: OperationOutcome with `code=not-found`, tx-issue-type `invalid-code`, message-id `Unknown_Code_in_Version`.
Ours: `code=not-supported`, "…post-coordinated expression validation is unsupported".

**D (lookup-icf-code).** `$lookup system=…/11/icf version=2026-01 code=b198`.
Expected: `code=b198`, `display=Other specified mental functions`, `name=$choice:ICD11ICF|…`, `property code=1363559646/other`, `classificationCode=b198`.
Ours: 404 "Unknown code system or edition http://id.who.int/icd/release/11/icf|2026-01".

**E (lookup-foundation).** `$lookup system=http://id.who.int/icd/entity code=http://id.who.int/icd/entity/257068234 property=code,parent`.
Expected: `name=$choice:ICD11FOUNDATION|…`, `property code=http://id.who.int/icd/entity/257068234`, `parent=http://id.who.int/icd/entity/135352227`.
Ours: 404 unknown code system.

**E2 (term-caps).** Expected `codeSystem` uris: `http://id.who.int/icd/entity`, `…/11/icf`, `…/11/mms`. Ours lists only `…/11/mms` (version 2026-01, filter concept is-a / descendent-of).

**F (lookup-mms-code).** `$lookup code=1A00 property=code,classificationCode,parent`.
Expected: `classificationCode=1A00`, `code=257068234`, `parent=135352227`.
Ours: the same, minus `parent`. lookup-mms-large-parent expects 299 `child` values plus `parent`; ours has neither.

**G (expand-adhoc-isa).** ValueSet `concept is-a XN7N1`.
Expected: `total=4`, with `contains=[824826401 XN7N1 {contains: 194483911, 21927667, 802386629}]`, each entry carrying the `classificationCode` property.
Ours: the same 4 codes, flat, `total=4`.

**H (expand-adhoc-enum).** ValueSet that enumerates `1A00`, `1A01`, `1A02`.
Expected: contains codes `2080365623`, `257068234`, `416025325` (entity ids), each with `classificationCode` 1A02, 1A00, 1A01.
Ours: contains codes `1A00`, `1A01`, `1A02` (the short codes echoed), with `classificationCode` the same.
vs-validate-adhoc (code `1A00` against that value set): expected `result=true`, `normalized-code=257068234`, and an information issue `CODE_NOT_IN_NORMAL_FORM`. Ours: `result=false`, not-in-vs.

**I (cs-validate-id).** `$validate-code url=mms code=257068234`.
Expected: `classificationCode=1A00`, `code=257068234`, `display=Cholera`, `result=true`.
Ours: the same, without `classificationCode`.

**J (cs-validate-coding-cc-wrong).** Coding `257068234` carrying extension `…/extension/classificationCode = 1A01`.
Expected: `result=false`, error `invalid`/`invalid-data` (a message naming 1A01), and `classificationCode=1A00`.
Ours: `result=true`, no issue.

**K (lookup-mms-pc-scales-required).** `$lookup code=684930313/other property=code,classificationCode,postcoordination`.
Expected: four `postcoordination` properties in WHO's axis order (associatedWith, hasCausingCondition `required=true`, hasManifestation, infectiousAgent). Each carries `axis` (Coding with display "Has causing condition"), `required`, `allowMultipleValues` and `valueSet`.
Ours: only `code` and `classificationCode`.
cs-validate-required-axis-empty expects a warning `business-rule`/`code-rule`, `ICD11_PC_REQUIRED_AXIS_EMPTY`, on `684930313/other|hasCausingCondition`.

**L (expand-pcs).** `$expand url=http://id.who.int/icd/release/11/mms/257068234/postcoordinationScale/infectiousAgent`.
Expected: a ValueSet with that url, `name=ICD11_mms_257068234_infectiousAgent`, `title="infectiousAgent for 1A00"`, `date=2026-01`, `total=3`, contains 194483911, 21927667, 802386629, with `classificationCode` on each.
Ours: 422 `Unable_to_resolve_value_Set_`.

**M (lookup-bad-system).** Expected issue `not-found` with `details.coding` tx-issue-type `not-found`. Ours: issue `not-found` with text only, no `details.coding`.
lookup-bad-language: expected 4xx `processing`/`invalid-display` "Invalid displayLanguage: 'zz'". Ours: 200 with a `warning` parameter and English display.

**N (lookup-mms-text).** `$lookup code=880462195 property=code,classificationCode,designation,definition`.
Expected: 42 parameters, including:
- `definition`, the English definition;
- for each of en, es and fr, a designation with use `hl7TermMaintInfra#preferredForLanguage` (the title);
- designations with use `http://id.who.int/icd/schema#{indexTerm, inclusion, fullySpecifiedName, longDefinition, diagnosticCriteria}`, in en, es and fr.

Ours: 10 parameters, with three titles as designations that carry no `use`, and no `definition`.

**O (lookup-mms-source).** Expected `property source = Coding{system http://id.who.int/icd/entity, code http://id.who.int/icd/entity/257068234, display Cholera}`. With `property=source.details`, the property also holds 9 `designation` parts (language, use, value) for en, es and fr. Ours: no `source`.

**P (expand-mms-total).** `$expand url=…icd11-mms-all count=0`.
Expected: `valueset-unclosed=true`, an unclosed reason, and `total=37211`.
Ours: the unclosed marker and reason "has a grammar and so has infinite members", and no `total`. In `src/engine/expand.rs` (around line 1504), the MMS branch removes `total` when the selection is open.

**Q (expand-adhoc-bad-code).** ValueSet naming `XXXX9`. Our raw response (`replay-r4/expand-adhoc-bad-code.json`) has `total=0`, a contained OperationOutcome warning `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE` `code-invalid`/`invalid-code`, and the `expansion-issue` extension, which matches `response:200`. Runner 7.0.5 throws a NullPointerException before comparing. Forced to the 4xx branch, it reports "should be 4xx but is 200", which is expected, because we take the 200 branch.

## 3. Non-expression cases: generic edition machinery or ICD-specific output?

Excluded here: B (41) and the expression parts of D (lookup-icf-pc, lookup-icf-pc-old, cs-validate-nf-icf-dot) and C (lookup-pc-uri-form). The generic behaviour described below is read from `src/edition/facts.rs`, `src/edition/typed.rs`, `src/edition/stored.rs`, `src/engine/expand.rs` and `src/catalog.rs`. The judgement about what each case would do after conversion is inference.

### Likely satisfied by the generic shared-schema code once the data is converted

- **A, `name`.** `ICD11MMS` and the title come from `code_system.name` and `title`. The `post-coordination-metadata` parameter still has to be accepted by the parameter policy; that is one line, but it is ICD-only (see below).
- **C, except lookup-pc-uri-form.** Generic `resolve()` looks only at `concept.code`. A URI that is not stored as an alias would come back as an unknown code, with the lookup-bad-code shape that already passes. This holds only if the converter does **not** put the URI into `alternate_identifier` (see section 4).
- **D and E as plain systems.** lookup-icf-code, expand-icf-total, lookup-foundation, lookup-foundation-bare, lookup-foundation-residual, expand-foundation-total and term-caps need nothing beyond plain concepts, `code_system` rows and literal properties (`code`, `classificationCode`, `classKind`, `notSelectable`). term-caps follows from serving the systems. expand-icf-total has the same "unclosed but counted" problem as P.
- **F, `parent`.** For a non-SNOMED edition, generic facts project a `concept_link` property as `{"code":<property code>,"valueCode":<target code>}`. A `property_def` named `parent` with `is_hierarchy=1` gives exactly the expected shape (`property[parent]: valueCode`), and the Foundation's 9 parents work the same way. **`child` does not come for free:** the generic inverse `child` exists only for SNOMED (`link_order`) and LOINC (`concept_set` kind 5) in `facts.rs`. That affects lookup-mms-chapter-x and lookup-mms-large-parent. The LOINC route (posting kind 5 on the hierarchy property) would need to be made generic. WHO's child order (`concept_parent.seq`) is irrelevant to the suite, because the runner sorts properties.
- **G.** `expand.rs` nests rows by the `parent` property in each row's facts, when `excludeNested` is false, offset is 0 and the page is closed. Today's reader emits no `parent` fact, so expansions stay flat. With `parent` from `concept_link`, the nesting code should produce the expected tree. Inference: not run.
- **L.** Editions can already carry stored ValueSets: `stored_value_set_urls` / `stored_value_set` read the `value_set` table, and both currently return nothing for MMS. The 25,354 scale ValueSets, each an include of `concept is-a <root id>` per `pc_scale_entity` row, fit `value_set.json`. v2 showed that once such a ValueSet is resolvable, expand-pcs, -count, -offset, -fr, vs-validate-in and vs-validate-out pass on the current reader. expand-pcs-filter ("eltor" in a display) should be met by the generic text index. expand-pcs-filter-code ("XN8" matching the start of a short code) is not, unless the short code is also indexed as searchable text.
- **M.** None of these are ICD-specific: `$lookup` unknown-system `details.coding`, rejecting an unknown `displayLanguage` on `$lookup`, and the message-id extension on an unresolvable ValueSet. They belong with the general-suite work.
- **P, expand-icf-total.** Partly generic. The edition count exists, but today an open grammar suppresses `total`. Keeping the unclosed marker and still reporting `concept_count` is a small engine change; the converter cannot do it alone.

### Need ICD-specific output or rules that the generic code does not produce

- **A, the parameter itself.** `post-coordination-metadata` is an ICD-only `$lookup` parameter. It must be accepted, and it decides whether K's metadata appears.
- **H.** Generic `resolve()` and `codes()` know only `concept.code`. The expected output requires that a short code given anywhere (enumerated include, validate input, filter value) resolves to the concept and is written out as the entity id in `contains.code`. Validation must add `normalized-code` and the `CODE_NOT_IN_NORMAL_FORM` issue. The current reader does part of this; `cs-validate-good` already passes with `normalized-code`. With the generic edition, resolving `alternate_identifier` for input and emitting the canonical code would be new generic behaviour: a short-code alias scheme.
- **I.** A `classificationCode` output parameter on `$validate-code` is not part of the generic validate response.
- **J.** Checking the `classificationCode` extension on a Coding is ICD-only. It is an error on the Foundation and on other systems, and there are 4 error kinds (`ICD11_CLASSIFICATION_CODE_WRONG` and others).
- **K.** The expected properties are nested `postcoordination` parts: `axis` is a Coding whose display is generated from the camelCase axis name (upstream `axisLabel`), `required` is a boolean, `allowMultipleValues` is a Coding in `…/schema/allowMultipleValues`, and `valueSet` is a string, all in WHO axis order. Generic literal output is flat, one `code`/`value` pair per row, so it cannot express this. The required-axis-empty warning on `$validate-code` is ICD-only as well.
- **N.** Generic facts for non-LOINC systems **drop `designation.use`** and insert a single `en-US` `preferredForLanguage` (`facts.rs`, around lines 350-362). The expected output keeps WHO use codes (`http://id.who.int/icd/schema#indexTerm` and others) and has a `preferredForLanguage` title for each of en, es and fr. The designation projection must change, either through an edition setting or ICD code. `definition` maps to `concept.definition` (English only; see section 4).
- **O.** `source` is a Coding into another code system. With `source.details` it nests that entity's definition, parents and designation parts inside the property. Nothing generic produces this.
- **Classification code always in expansions.** The expansions that are expected to work (expand-pcs, -adhoc-*, -inline-vs) carry `classificationCode` on every row unrequested. Today an ICD branch in `expand.rs` (around line 1777: `always = native && system == ICD11_MMS && code == "classificationCode"`) does that, and `catalog.rs:2641` supplies the property uri `http://id.who.int/icd/schema/code`. Dropping the ICD reader needs a per-edition "mandatory expansion property" setting, or these cases regress.
- **ICD branches outside `edition.rs`.** Beyond the 9 `ICD11_MMS` conditionals in `src/edition.rs`, there are ICD branches in `catalog.rs` (3: edition id `x-icd11-mms`, the classificationCode uri, open/closed), `engine/expand.rs` (3: grammar total, always-classificationCode), `http.rs` (1: capability filters), `edition/facts.rs` (2), `edition/stored.rs` (2) and `edition/typed.rs` (1). Step (c) has to account for these as well.

## 4. Proposed AGENDA-69 table mapping, checked against both schemas

The two schemas compared are the WHO importer database (`.schema`, row counts below) and the shared schema (`loinc-2.82.db .schema`). Below, "fits" means there is a column of the right kind; "no natural home" means one of: a new table, a JSON blob, or a convention.

| WHO importer item (rows) | Proposed home | Assessment |
|---|---|---|
| `system` (3: mms, icf, foundation) | one `code_system` row per file | **Needs one file per system.** `concept` has no system column, and `concept_code` is a UNIQUE index on `code`. 95 MMS entity ids also occur in ICF, for example `1363559646/other`, which is VV0Y in MMS and b198 in ICF. MMS and ICF therefore cannot share one file unless codes are qualified; `id_base` blocks do not help while `code` is unique. |
| `system_title` (9: per-language titles) | `code_system.title` | Only one title fits. No test needs the es/fr titles. Otherwise they need `cs_config` or `code_system.resource`. |
| `system.is_tree`, `api_root`, `uri_stem`; `meta` (11), including `fhirTerminologyCapabilities` | `provenance` / `cs_config` | Fits as key/value. |
| `concept.entity_id` | `concept.code` | Fits for MMS and ICF. For the Foundation the code must be `concept.uri`, not `entity_id`; the suite requires that (lookup-foundation, and lookup-foundation-bare rejects the bare id). |
| `concept.uri` | AGENDA says `alternate_identifier` | **Should not be an alias.** The suite rejects the full URI as a code in MMS and ICF, in every operation (C cases, and doco "Codes vs entity ids"). The URI is system + '/' + id, so it needs no storage. |
| `concept.code` (short code; MMS 35,692, ICF 1,587) | `alternate_identifier` for input; `concept_literal` `classificationCode` for output | Fits in principle, with three caveats. (1) `alternate_identifier.scheme_id` is "concept_id of the identifier scheme", and the only existing reader (`facts.rs:503`) joins it to a scheme concept by code. ICD has no scheme concept, so a synthetic concept row would be needed, and it must be kept out of counts and expansions (e.g. placed above `active_count`). (2) Generic `resolve()` does not read `alternate_identifier` at all (see H). (3) Expressions written in short codes (`1A00&XN8P1`) still need the expression layer. |
| `class_kind`, `selectable`, `residual` | `concept_literal` | Fits, as `classKind` (code), `notSelectable` (boolean, only when false) and `residual` (code; never output by upstream or the suite). |
| `block_id`, `code_range`, `browser_url` | `concept_literal` (string) | Fits. Upstream outputs `blockId`, `codeRange` and `browserUrl` on request; no test asks for them. |
| `depth`, `child_count` | none | Derivable; not needed. |
| `source_uri` (MMS 31,837, ICF 1,158) | not in the AGENDA list | **No natural home.** The value is a Coding into another code system. `concept_link` targets a concept in the same file. `external_map` has `equivalence NOT NULL`, and its generic output is a mapping, not a `source` property. `source.details` also needs the Foundation entity's definition, parents and designations. A literal `source` string plus ICD code that opens the Foundation edition would work; nothing generic produces the output. |
| `lft`, `rgt` (nested sets) | `system_order` and closure postings | Fits. Preorder linearization order goes in `system_order` or `concept_order`, descendant sets in `concept_set`. |
| `concept_parent` (with `seq`; MMS 37,183, ICF 1,663, Foundation 79,647) | `concept_link` + `property_def parent is_hierarchy=1` | Fits for parent. `seq` (WHO order) has no column. `concept_link`'s primary key orders by target, and `link_order` exists only in SNOMED files. No test depends on the order. |
| `concept_closure` (912,096) | `concept_set` postings | Fits. |
| `designation`, kind `title` | `concept.display` + `designation` (preferred, `use_id` NULL) | Fits. Generic output then needs per-language `preferredForLanguage` (N). |
| `designation`, kind `definition` (en, es, fr: 8,128 each in MMS) | `concept.definition` | **Only one language fits.** `concept.definition` is a single TEXT column, and upstream returns the definition in the display language. es/fr definitions need a designation with a reserved use plus an exclusion rule. Upstream excludes `definition` from designations, and the suite's lookup-mms-text lists no definition designation. |
| `designation`, other kinds (`longDefinition`, `codingNote`, `fullySpecifiedName`, `diagnosticCriteria`, `indexTerm`, `inclusion`) | `designation` + `designation_use` (system `http://id.who.int/icd/schema`, code = kind) | Fits as storage. Generic lookup strips the use (N). `seq` has no column (designation_id order can stand in). |
| text index | `text_word` / `search_*` | Fits for words in titles, names and index terms. Short-code prefix search (expand-pcs-filter-code) has no generic home unless the short code is indexed as a term. |
| `concept_reference` (MMS: exclusion 14,759, of which 4,888 resolved; foundationChildElsewhere 14,907, of which 4,969 resolved; relatedMaternal 10,431 and relatedPerinatal 9,408, of which 0 resolved; similar for ICF and Foundation) | not in the AGENDA list | **No natural home for unresolved rows.** `concept_link` needs a `target_id` in the file. Most rows carry only `target_uri`, `foundation_uri` or `label`. Neither upstream nor the suite outputs them (doco: "Not checked, because $lookup does not expose them"), so they can be left out for now. |
| `pc_scale` (25,354; MMS 23,041 over 37,183 concepts with scales, ICF 2,313 over 1,543) | "post-coordination scales as value sets plus the axis attributes" | **The ValueSet half fits**: `value_set` with `json` holding `compose.include[].filter`, since `vs_include` has no filter column. **The axis attributes have no natural home.** Each concept needs an ordered list of (axis uri, axis_name, required, allow_multiple, value_set_uri, seq). `concept_literal` is one value per (property, group). Using `group_id` per axis (SNOMED role-group style) could store the tuple, but generic output flattens groups and loses the nesting K needs. Putting the attributes into each ValueSet's JSON (extensions) leaves lookup without an indexed, ordered list of a concept's axes. Choose one explicitly: a side table, or a grouped-literal convention that ICD code reads. |
| `pc_scale_entity` (158,930; all `target` resolved) | ValueSet includes, one `is-a` filter per root, in `seq` order | Fits inside `value_set.json`. The expression binder also needs "which axes of stem S admit value V" quickly. In the WHO database that is `pc_scale_entity_t` plus the closure. In the shared schema it is a membership test against up to 25k stored ValueSets, so an index will be needed. |
| `concept.blob` (native JSON, every concept), `fhir_sample` (1,500), `crawl_lang` (331,323), `problem` (0) | none, or `concept_json` | Import provenance; nothing in the suite reads it. |

## 5. Passing cases that pass trivially

The 18 passing on both releases are: cs-validate-good, cs-validate-good-display, cs-validate-bad-display, cs-validate-bad-code, cs-validate-case, cs-validate-lang, expand-adhoc-enum-id, expand-pcs-id-form, expand-pcs-code-form, vs-validate-adhoc-out, expand-mms-extension-total, expand-mms-medicaments-total, subsumes-chapter, subsumes-subsumed-by, subsumes-unrelated, translate-ciel2a, translate-ciel2b and translate-ciel3a.

- **vs-validate-adhoc-out passes trivially.** It expects XN8P1 to be not-in-vs for the enumerated value set (1A00, 1A01, 1A02). We say not-in-vs, but we also say not-in-vs for 1A00 and 257068234 against the same value set (vs-validate-adhoc, vs-validate-adhoc-id, category H). Our membership check rejects every code there. The answer is right by accident.
- **translate-ciel2a, 2b and 3a pass on literal string equality with the ConceptMap**, with no understanding of the expression.
  - 2a sends `1A9Z/XN8JY` and the map lists exactly that.
  - 3a sends `2131977134/other/2124171981` and the map lists exactly that.
  - 2b expects *no* match: the id-form code against a map in short-code form, because "the map's own codes are not normalised". We give no match because we never normalise anything.

  These stay correct only if the future expression layer does not normalise ConceptMap source codes. translate-ciel3b, which needs the *input* normalised, fails today.
- **lookup-mms-pc-scales-no-metadata (passes with the v1 proxy; fails in the baseline on `name`).** It asserts there are *no* postcoordination properties, and we never emit any. It passes because of an omission.
- **expand-adhoc-enum-id passes because the enumerated code is already the entity id.** We echo it unchanged, which happens to be right. With short codes (H) the same path is wrong.
- **The rest pass for the right reason**, judged from the response bodies (`replay-r4/`):
  - cs-validate-bad-code, cs-validate-case and cs-validate-bad-display return the right issue type and message, and the correct `normalized-code`.
  - cs-validate-lang returns the French display and `invalid-display`.
  - The subsumes cases rest on nested sets.
  - The two count-only totals over is-a filters (17,752 and 6,470) come from nested-set ranges.
  - expand-pcs-id-form and expand-pcs-code-form resolve both id and short-code filter values.

## Verified vs inferred, in brief

- **Verified by running:**
  - the failing sets on R4 and R5, and the assignment of every case;
  - A (8 pass once the parameter is stripped and `name` rewritten);
  - L's six non-text cases, and F's 8 cases (pass with simulated data);
  - I for the two POSTed cases;
  - Q's raw body;
  - the 4xx branch of C's three runner-blocked cases (fails only on `not-supported` vs `code-invalid`).
- **Read from response diffs:** B, C, D, E, E2, G, H, J, K, M, N, O and P.
- **Inferred, not run:** what the generic edition code would do after conversion (section 3), I for the two GET cases, and whether G's nesting conditions hold for a converted edition.

## Files

- `categories.py`: case-to-category map, with a check against `test-results.json`.
- `replay.py`, `replay-r4/`: direct requests to the server and their raw responses.
- `proxy.py`: diagnostic proxy (levels 1-3).
- `v1-r4`, `v1-r5`, `v2-r4`, `v3-r4`, `v1-4xx`: full runner outputs.
- `v1-sidebyside.txt`: condensed expected-vs-actual for every v1 failure.
- `fail-r4.txt`, `fail-r5.txt`, `v1-fail*.txt`, `v2-fail.txt`, `v3-fail.txt`: first error line per failing case.
