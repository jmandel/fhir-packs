# tx-terminology/1: one idea, one expression — a consistency review across ten terminologies

Scope: the meta keys, `behaviour.*` settings, `property` catalog, `item_use` and `code_system` of the
files in `editions-t1r2/`, read against `tx/sqlite-v2/README.md` and `schema.sql` (JS, task204),
`src/edition/format1.rs`, `file_facts.rs`, `engine/lookup.rs` and `crates/tx-import` (Rust).

Systems, with the abbreviations used below: SNOMED CT (SCT, `sct-intl-20250201`; all 25 SCT
files carry the same settings), LOINC (LNC, `loinc-2.83`; 2.81 and 2.82 are the same), RxNorm
(RXN, `rxnorm-03022026`), ICD-11 MMS / ICF / Foundation (MMS, ICF, FND), NDC (`ndc-20261117-t1`),
OMOP (`omop-20240716`, a 189-concept fixture), UNII (`unii-2024-06-22`), CPT (`cpt-2023-t1`; key and
property names only).

How each claim was checked:
- **[Q]** I ran a read-only sqlite query against the file.
- **[C]** I read the reader or importer code.
- **[D]** It comes from the README or schema comments only.

The dump script's `code_system` section failed on every system (`no such column: url`; the column
is `uri`), so I queried `code_system` myself.

---

## 0. Findings in brief

1. **Six files carry LOINC's `$lookup` property order** [Q][C]. CPT, MMS, ICF, FND, NDC and UNII all
   have `behaviour.lookupOrder = {"ranks":{"CLASS":0,"COMPONENT":1,…,"RELATEDNAMES2":12},"concept":8,"other":10}`.
   It is LOINC's axis order, copied into `crates/tx-import/src/importers/{icd11,ndc,cpt,unii}.rs`
   with the comment "the order the reader applied before the key". For ICD-11 and NDC the Rust engine
   then re-sorts the properties with a list hard-coded by system URI (`engine/lookup.rs` ~589-660).
   The real order for those systems is therefore in code, and the file states a false one.
2. **"Which concepts" is said in six places, all of them shaped differently:** `behaviour.domain`
   (RXN), `ix.ix_word.names.items.conceptsWith` (RXN), the hidden rules of the named text-search
   algorithms, `behaviour.wholeActiveOnly` (SCT), `behaviour.wholeSystem` (OMOP, UNII) and
   `behaviour.expansionLimit` (CPT). RxNorm says "not archived" three times: as `domain = "SUPPRESS"`,
   as `conceptsWith = "SUPPRESS"`, and inside `textSearch = "rxnorm"`.
3. **Concept status has five expressions:**
   - `concept.active`, everywhere;
   - a `role = 'status'` literal that is reported (LNC `STATUS`);
   - a `role = 'status'` literal with `report = 'never'`, which the Rust reader treats as a different
     kind of status (RXN `status`; `facts.rs` `rxnorm_expansion_status`);
   - a plain string literal that copies `concept.active` (NDC `active` = `"true"`/`"false"`);
   - an unmarked literal (OMOP `invalid-reason`, while every OMOP concept is `active = 1`).

   `deprecatedStatus` is the one key that says what a status value means, and only RxNorm uses it.
4. **Filters have three expressions that contradict each other.** One is the catalog's `filterable`
   and `filter_ops` columns, another is the closed list `behaviour.filters`, and the third is filters
   that live in code (the LOINC names, `CUI:`). MMS, ICF and FND mark 9 properties `filterable = 1`,
   yet their closed list allows only `concept is-a / descendent-of`. OMOP marks `domain-id` and
   `standard-concept` filterable, yet its list allows only a virtual `domain` filter.
5. **Designation listing is spread over 11 keys, and four of them are about repeated texts.**
   - `displayDesignation`, `distinctDesignationTexts`, `keepDuplicateDesignations` and
     `plainDesignationIsDisplay` all decide which repeated texts are dropped.
   - `preferredForLanguage` and `designationUses` decide which use a designation shows.
   - CPT stores its designation types as an item literal (`designationType`, with
     `lookupDesignationCode`) instead of as `item_use` rows like every other system.
   - Definitions are stored three ways: SCT uses kind 1 with a use; ICD-11 uses kind 1 without a use
     plus `longDefinition` as a kind 0 term; CPT uses kind 1 without a use.
6. **Order is said by four keys with four shapes in two namespaces, and the value words disagree.**
   `expansionOrder "stored"` and `searchTieBreak "rank"` both mean the `ix_order` order.
   `searchTieBreak "code-length"` and `linkOrder "target-int"` both mean "a numeric code compared as
   a number". `ids` and the absent `searchTieBreak` both mean concept id.
7. **Version matching:** the files use three algorithm names (`url`, `natural`, `date`) but one
   behaviour, a prefix match (`catalog.rs` `version_matches_by_algorithm`: everything except `semver`
   and `integer` is `starts_with`). `url` is not a FHIR versionAlgorithm code. RxNorm's `date` plus
   `versionFormat = "MMDDYYYY"` restates `code_system.release_date`, which the file already holds
   (2026-03-02) [Q].
8. **Defaults favour whichever system was written first, not the common or FHIR case.**
   - `preferredForLanguage` is true in 7 of 10 systems, but its default is false.
   - `displayLanguage` is set to `"en-US"` by all 10, so it is a universal fact stored as a per-file
     override.
   - `declaresProperties` defaults to true and only the three original systems turn it off.
   - `generalizesExcludesSelf` (SCT) contradicts FHIR's definition of `generalizes`, which includes
     the concept itself.

My proposal (sections 3 and 4) does four things:
- It moves per-concept facts into `concept` columns with id-range contracts (`active`, a new
  `listed`, `not_selectable`).
- It moves per-property, per-use and per-status-value facts onto the catalog rows they describe.
- It gives filters their own table, shaped like FHIR `CodeSystem.filter`.
- It groups the system-wide keys that remain under `select.*`, `lookup.*`, `designations.*`,
  `order.*`, `search.*`, `version.*`, `maps.*` and `messages.*`, with JSON values and one shared
  word list.

---

## 1. The matrix

Notation: `·` means absent (the default applies); `=` means the same value as the cell to the left;
quotes are JSON strings as stored. MMS and ICF are identical except where noted.

### 1.1 Meta keys (not `behaviour.*`)

| key | SCT | LNC | RXN | MMS/ICF | FND | NDC | OMOP | UNII | CPT | note |
|---|---|---|---|---|---|---|---|---|---|---|
| `format` | tx-terminology/1 | = | = | = | = | = | = | = | = | **all identical** |
| `requires` | ["identifier-text"] | = | = | = | = | = | = | = | = | **all identical** |
| `languages` | ["en"] | 22 tags, "en-US" first | ["en-US"] | ["en","es","fr"] | = | ["en"] | ["en"] | ["en"] | ["en"] | English is written as `en` or `en-US` depending on the system |
| `displayContexts` | SCT display refsets | · | · | · | · | · | · | · | · | **SCT only** |
| `moduleDependencies` | list | · | · | · | · | · | · | · | · | **SCT only** |
| `edition` | 900000000000207008 | · | · | · | · | · | · | · | · | **SCT only** |
| `titles` | · | · | · | {en,es,fr} | = | · | · | · | · | **ICD-11 only** |
| `propertyUris` | · | · | · | 4 pairs (code, classKind, classificationCode, notSelectable) | = | · | · | · | · | **ICD-11 only**; repeats `property.uri`, and its order is a property order |
| `derived-by-importer` | ix_key normalForm, ix_order walk | rank, ids, walk | **absent** [Q] | walk | walk | walk, rank, ids | walk | walk | walk | RXN has `ix_order` `rank`/`ids` but does not list them (the file came from the JS importer before it wrote the key) |
| `linkOrder` (plain text, not JSON) | · (property) | seq | · | property-seq | = | · | target-int | · | · | each value is used by one system |
| `searchTieBreak` (plain text) | code-length | display | code | rank | = | code | code | code | code | no file uses the default (concept id) |
| `ix.ix_word.format` | text-match/1 | = | = | = | = | = | = | = | = | **all identical** |
| `ix.ix_word.names` | items {active, designations}, counts | display en, items {designations, excludeUses [RELATEDNAMES2]} | items {designations, conceptsWith SUPPRESS, language en} | items {designations, includeUses [null, indexTerm, inclusion, fullySpecifiedName]} | = | items {designations} | = | = | = | **`items.designations = true` everywhere**, a candidate default |
| `ix.ix_word.stemmers` | en Porter | 17 languages (9 `none`) | en Porter | en Porter, es/fr snowball | = | en Porter | = | = | = | `en: natural:PorterStemmer` everywhere |
| `ix.ix_order.walk.reached` | 371737 | (has walk) | · (no walk) | 37211 / 1665 | 71565 | 1049697 | 189 | 154561 | 11064 | |
| `ix.ix_key.normalForm.stats` | yes | · | · | · | · | · | · | · | · | SCT only, informational |

### 1.2 `behaviour.*`

| key | default | SCT | LNC | RXN | MMS/ICF | FND | NDC | OMOP | UNII | CPT | marks |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `displayLanguage` | default_language | "en-US" | = | = | = | = | = | = | = | = | **set identically by all 10** |
| `versionAlgorithm` | null (exact only) | "url" | "natural" | "date" | "date" | "date" | "date" | "date" | "date" | "date" | set by all 10; the default is used by none; all three values give the same prefix match [C] |
| `lookupOrder` | null | own | own (+13 map keys) | own, `byCode` | **LOINC copy** | **LOINC copy** | **LOINC copy** | own | **LOINC copy** | **LOINC copy** | set by all 10; 6 files carry LOINC's ranks |
| `preferredForLanguage` | false | · | · | · | true | true | true | true | true (no item has `preferred = 1`, so it does nothing) [Q] | true | default equals the 3 original systems; 7 of 10 override it |
| `expansionOrder` | "ids" | "stored-self-first" | "stored" | "stored" | · | · | "stored" | · | · | · | |
| `textSearch` | null | "snomed" | "loinc" | "rxnorm" | "icd11" | "icd11" | · | · | · | · | named algorithms |
| `grammar` | null | "snomed" | · | · | "icd11" | **·** | · | · | · | "cpt" | FND has no grammar but does have `aliases` |
| `lookupName` | "name" | · | "title" | · | "title" | "title" | · | "title" | · | · | |
| `declaresProperties` | true | false | false | false | · | · | · | · | · | · | default is the opposite of the 3 original systems |
| `displayDesignation` | "first" | "none" | "distinct" | "first" (= default, written anyway) | · | · | · | · | · | · | |
| `inactiveDesignations` | "omit" | "status" | · | "plain" | · | · | · | · | · | · | |
| `implicitValueSets` | null | "snomed" | "loinc" | · | · | · | · | "omop" | · | · | |
| `implicitMaps` | null | · (SCT maps exist but in code [C]) | 12 maps | · | · | · | · | 11 maps + `used` | · | · | |
| `filters` | null (catalog decides) | · | · | · | concept is-a / descendent-of | = | inactive, kind, category, code-type | domain (virtual: `property` domain-id, `where` standard-concept = S) | [] | kind, modifier, modified | |
| `aliases` | null | · | · | · | {parameter, extension} | {extension} (0 identifier rows [Q]) | · | {literals: code-type, synonym} | · | · | three unrelated fields in one key |
| `filterLocateMessage` | null | · | "Not a valid code: {code}" | · | · | · | · | "Code '{code}' is not in the value set" | · | · | |
| `keepDuplicateDesignations` | false | · | · | · | true | true | · | · | · | · | ICD-11 only; JS refuses `true` |
| `domain` | null | · | · | "SUPPRESS" | · | · | · | · | · | · | **RXN only** |
| `deprecatedStatus` | [] | · | · | ["archived"] | · | · | · | · | · | · | **RXN only** |
| `designationUses` | "keep" | · | · | "drop" | · | · | · | · | · | · | **RXN only** |
| `distinctDesignationTexts` | false | · | · | true | · | · | · | · | · | · | **RXN only** |
| `versionFormat` | null | · | · | "MMDDYYYY" | · | · | · | · | · | · | **RXN only** |
| `displayRegex` | "display" | "designations" | · | · | · | · | · | · | · | · | **SCT only** |
| `generalizesExcludesSelf` | false | true | · | · | · | · | · | · | · | · | **SCT only**; against FHIR |
| `wholeActiveOnly` | false | true | · | · | · | · | · | · | · | · | **SCT only** |
| `lookupDefinition` | true | false | · | · | · | · | · | · | · | · | **SCT only** |
| `wholeSystem` | "list" | · | · | · | · | · | · | "refuse" | "empty" | · | |
| `filterCheckMessage` | null | · | · | · | · | · | · | set | · | · | **OMOP only** |
| `locateMessage` | null | · | · | · | · | · | · | · | set | · | **UNII only** |
| `plainDesignationIsDisplay` | false | · | · | · | · | · | · | · | true | · | **UNII only** |
| `expansionLimit` | 0 | · | · | · | · | · | · | · | · | 1000 | **CPT only** |
| `lookupCopyright` | false | · | · | · | · | · | · | · | · | true | **CPT only** |
| `lookupDesignationCode` | null | · | · | · | · | · | · | · | · | "designationType" | **CPT only** |
| `unknownCodeVersion` | false | · | · | · | · | · | · | · | · | · | in Rust `KNOWN_KEYS` and `format1.rs`; not in the README; set by no file [C] |

Count: 33 behaviour keys. **18 are set by exactly one system** (19 counting the ICD-11 family as one).
**One** is set identically by all 10 (`displayLanguage`). **Two** are set by all 10 with different
values, so their defaults are never used (`versionAlgorithm`, `lookupOrder`).

### 1.3 `property` catalog: non-default columns per system [Q]

| column | SCT (169) | LNC (57) | RXN (65) | MMS/ICF (14) | FND (14) | NDC (35) | OMOP (31) | UNII (0) | CPT (3) |
|---|---|---|---|---|---|---|---|---|---|
| `uri` | 164 | 56 | 65 | 12 | 12 | **0** | **0** | – | **0** |
| `display` | 4 | 57 | 65 | 2 | 2 | 0 | 0 | – | 0 |
| `concept_id` | 26 (refsets) | 0 | 0 | 0 | 0 | 0 | 0 | – | 0 |
| `role` | 2 × language | STATUS = status | status = status | 0 | 0 | 0 | 0 | – | 0 |
| `subsumption` | 116680003 | parent | **0** | parent | parent | 0 | **0** (has `Is a`/`Subsumes` links) | – | 0 |
| `closure_from` | · | parent ← ancestor | · | · | · | · | · (schema comment says "LOINC, OMOP") | – | · |
| `inverse_of` | child | child, AnswerList | · | child | child | · | · | – | · |
| `ordered` | · | Answer | · | · | · | · | · | – | · |
| `filterable` | 167 | 56 | 59 | 9 (but the closed list allows only concept) | 9 | 3 | 2 (but the list allows only `domain`) | – | 2 |
| `filter_ops` | · | copyright ["="] | 59 × ["=","in"] | · | · | · | · | – | 2 × ["="] |
| `refinable` / `wildcard` | 138 / 137 | 0 | 0 / **50** (RXN has no ECL; JS importer: wildcard marks a RELA rather than a REL [C]) | 0 | 0 | 0 | 0 | – | 0 |
| `report` | named (definitionStatusId, semanticTag) | never (copyright) | never (SUPPRESS, status, `@` rows), named (relations) | named (child, browserUrl), never (residual), always (classificationCode) | named, never | never (kind) | · | – | never (modifier) |
| `reported_as` | parent, sufficientlyDefined | · | · | · | · | · | · | – | · |
| `also_asked_as` | moduleId ["module"] | Answer ["answer-list"] | · | · | · | · | · | – | · |
| `true_value` | definitionStatusId | · | · | · | · | · | · | – | · |
| `name_any_case` | 0 | 0 | 3 (TTY, SAB, STY) | 0 | 0 | 0 | 0 | – | 0 |
| `value_any_case` | 8 literals | 11 literals | 5 literals | **0** | 0 | **0** | **0** | – | **0** |
| `default_value` | · | STATUS NotStated | · | · (notSelectable is stored only where true [Q]) | · | · | · | – | · |
| `match_display` | 0 | 45 links | 0 | 0 | 0 | 0 | 0 | – | 0 |
| `selects_members` | 0 | answers-for | 0 | 0 | 0 | 0 | 0 | – | 0 |
| `by_target` / `by_subject` | 132 / 0 | 1 / 0 | 0 / 0 | 1 / 1 (shortCode) | 1 / 1 | 0 / 1 (code11) | 0 / 0 | – | 0 / 0 |
| `named_links` | 0 in intl (README: every shape `both`) | 0 | 0 | 0 | 0 | 0 | 0 | – | 0 |
| `presentation` | 141 | 55 | 0 | 0 | 0 | 0 | 20 links {"value":"coding"} | – | 0 |
| `fields` | 26 records | 0 | 0 | 2 records | 2 | 0 | 0 | – | 0 |
| `fhir_type` | 8 | 11 | 5 | 9 | 9 | 34 (all `string`, including dates and booleans) | 11 | – | 3 |

### 1.4 `item_use` [Q]

| system | uses | `role` | `reported_as` |
|---|---|---|---|
| SCT | Synonym, FSN, Definition | synonym, fsn, – | – |
| LNC | LONG_COMMON_NAME, SHORTNAME, RELATEDNAMES2, DisplayName, ConsumerName, LinguisticVariantDisplayName, PartName | name, name, –, –, –, name, – | RELATEDNAMES2 |
| RXN | 23 TTYs | – | – |
| MMS/ICF | longDefinition, indexTerm, inclusion, **fullySpecifiedName**, codingNote, diagnosticCriteria | **all NULL**, so ICD-11's fully specified name has no `fsn` role | – |
| FND | fullySpecifiedName, inclusion, longDefinition, diagnosticCriteria | NULL | – |
| NDC, OMOP, UNII, CPT | none | | |

### 1.5 `code_system` [Q]

| column | SCT | LNC | RXN | MMS | ICF | FND | NDC | OMOP | UNII | CPT |
|---|---|---|---|---|---|---|---|---|---|---|
| name | SNOMED CT International Edition | LOINC | RxNorm | ICD11MMS | ICD11ICF | ICD11FOUNDATION | NDC Codes | OMOP_Concepts | UNII Codes | CPT |
| `resource.name` | "SCT Intl" | – | – | "ICD-11 MMS" | "ICD-11 ICF" | "ICD-11 Foundation" | – | OMOP_Concepts | UNII Codes | CPT |
| title | set | set | set | set | set | set | set | set | **NULL** | **NULL** |
| release_date | 2025-02-01 | **NULL** | 2026-03-02 | NULL | NULL | NULL | 2026-11-17 | NULL | 2024-06-22 | NULL |
| case_sensitive | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| hierarchy_meaning | is-a | is-a | NULL | is-a | is-a | is-a | NULL | NULL | NULL | NULL |
| default_language | en-US | en-US | en-US | en | en | en | en | en | en | en |
| compositional | 1 | **NULL** | NULL | 1 | 1 | **0** | NULL | NULL | NULL | 1 |
| active / total | 371737 / 519624 | 255042 / 257266 | 128902 / 336430 | all | all | all | 396156 / 1049697 | all 189 (23 have invalid-reason D/U) | all | all |
| `resource` shape | {id, name, extension} | **{id} only** | **{id} only** | full CodeSystem without concepts | = | = | = (no name) | = | = | = (with copyright) |

The same fact is written two ways here:
- A system's name appears twice with different values (`code_system.name` and `resource.name`).
- `compositional` uses NULL in some files and 0 in others.
- `code_system.resource` is a full CodeSystem for seven systems and a bag holding only the id for
  LNC and RXN.

---

## 2. Same idea, different expression

For each idea: how each file says it today, whether the files agree, and a proposed single
expression. Section 3 collects the proposals.

### 2.1 Which concepts exist, are selectable, and are listed

What is stored [Q]:
- **RXN.** 336,430 concepts. Active: 128,902 (SUPPRESS N/E). **Obsolete:** 99,140, with
  `active = 0`, `status` = obsolete and SUPPRESS = O; their atoms are active items. **Archived:**
  108,388, with `active = 0`, `status` = archived, **no SUPPRESS row**, and their atoms stored as
  `active = 0` items. `domain = "SUPPRESS"` means "concepts with any SUPPRESS literal", which is
  exactly "not archived". SUPPRESS is a per-atom flag of RXNCONSO standing in for "is in RXNCONSO".
- **SCT.** Inactive concepts are `active = 0` and have no active is-a links. `wholeActiveOnly`
  keeps them out of the whole-system selection and walk roots, but filters (refsets,
  `concept in`) can still select them.
- **LNC.** Every concept can be selected. DISCOURAGED concepts are `active = 0`, and so is nothing
  else (see 2.2).
- **NDC.** 653,541 inactive concepts can all be selected. The whole system lists all 1,049,697.
- **OMOP.** The whole system is refused (`wholeSystem = "refuse"`). UNII's whole system is empty.
  CPT's expansions stop at 1,000 (`expansionLimit`).
- **MMS/ICF/FND.** Every concept is active. 1,547 MMS concepts are `notSelectable` (block,
  chapter, window); FHIR lists those as abstract. In MMS, classKind block/chapter/window coincides
  exactly with notSelectable [Q], so the two literals repeat each other.
- **Text search:**
  - RXN applies its domain twice, once in `conceptsWith` and again inside the `rxnorm` algorithm.
    The Rust reader also builds RxNorm search names from its own SQL ("every atom … archived ones
    too", `search.rs` `visit_rxnorm_names`) rather than from `ix.ix_word.names` [C].
  - SCT restricts search to active items in `names` and to active concepts in the algorithm.

These are three facts mixed together:
1. **Per concept: is it reachable by intensional selection at all?** RxNorm archived: no;
   everything else in every file: yes. Today this is `domain` plus `conceptsWith`, written as
   "has a row of property X".
2. **Per system: does a whole-system include hold inactive concepts?** SCT no, others yes. Today
   this is `wholeActiveOnly`.
3. **Per system: what a whole-system include does** (list, empty, refuse) **and its size limit.**
   Today this is `wholeSystem` and `expansionLimit`.

Decision on `domain` (the owner's example): **(b), existing structure.** It is a fact about each
concept, like `active`. It should be a `concept` column with an id-range contract, so a reader gets
it as one bitmap:

```
concept.listed INTEGER NOT NULL  -- 0: the code is known ($lookup, $validate-code find it) but no
                                 -- whole-system include, filter, count or text search selects it
code_system.listed_count         -- ids 1..A active, A+1..L listed inactive, L+1..N unlisted
```

- RXN writes `listed = 0` for the 108,388 archived concepts; every other system writes 1.
- `behaviour.domain` and `conceptsWith` go away. The text-search base set becomes "listed
  concepts", which is a format rule and not a per-system one.
- The name is "listed", not "selectable", because FHIR `notSelectable` means something else
  (listed, but abstract).

`wholeActiveOnly` and `wholeSystem` merge into one enum, `select.wholeSystem`, with values `all`
(default), `active` (SCT), `empty` (UNII) and `refuse` (OMOP). `expansionLimit` becomes
`select.maxCodes` (CPT 1000). It is a real general concept, a licence limit; name it by its meaning.

### 2.2 Concept status, inactive, deprecated

[Q] unless marked.

| system | FHIR `inactive` from | status values stored | how stored | reported? | deprecated |
|---|---|---|---|---|---|
| SCT | `concept.active` | – (the inactivation reason is a refset record 900000000000489007) | – | – | – |
| LNC | `concept.active`, but only DISCOURAGED is 0. DEPRECATED (6,018) is **active = 1**, TRIAL and ACTIVE are 1, and 69,924 concepts have no STATUS (default_value NotStated) | ACTIVE, TRIAL, DISCOURAGED, DEPRECATED | literal, `role = 'status'` | yes, by default (`report` NULL) | none: the JS reader's `isDeprecated` is always false [C] |
| RXN | `concept.active` | obsolete, archived (active concepts have none) | literal `status`, `role = 'status'`, `report = 'never'`, `filterable = 0` | only for inactive concepts on expansion and validation rows. The Rust reader treats `role = status` plus `report = never` as a separate mechanism (`rxnorm_expansion_status`) [C] | `deprecatedStatus = ["archived"]` |
| NDC | `concept.active` | – | a string literal `active` = "true"/"false" that copies `concept.active` exactly [Q]; the JS `getStatus` gives "active"/"inactive" [C] | the literal, as a property | – |
| OMOP | `concept.active`, which is 1 for all, **including the 23 concepts with invalid-reason D or U** | – | literal `invalid-reason` (role NULL) | as a property | – (main: `isDeprecated` false) |
| ICD-11 | all active | – | `notSelectable` literal, stored only when true | yes | – |
| UNII, CPT | all active | – | – | – | – |

Two points:
- **The expressions differ.** `report = 'never'` is being used to change what a status means, the
  `active` literal in NDC copies a column, and the deprecated mapping is a meta list for one
  system.
- **The facts may differ by accident.** LOINC calls DEPRECATED active and DISCOURAGED inactive,
  following main's `cs-loinc.js` (`#statusIsInactive` is `status == 'DISCOURAGED'`). OMOP calls
  invalid concepts active, following main. These are parity choices, but the file states them as
  facts. Once they are data, the owner can decide each one in one place.

Proposal:
- **Status values carry their meaning in the catalog.** Extend `value_label` (renamed
  `value_info`) with `inactive` and `deprecated` columns, used on the row of the `role = 'status'`
  property:
  - RXN: obsolete (inactive 1, deprecated 0); archived (inactive 1, deprecated 1).
  - LNC: ACTIVE 0/0, TRIAL 0/0, DISCOURAGED 1/0, DEPRECATED 0/0 as today (or 1/1 if the owner wants
    FHIR's sense), and NotStated 0/0.
  - OMOP: make `invalid-reason` the status property (`role = 'status'`), with D and U as values
    (0/0 today, to match main).
- `behaviour.deprecatedStatus` goes; this is **(b)**.
- **One meaning of `report`.** Whether the status is listed in `$lookup` becomes an ordinary
  `report` value. The rule "status of an inactive concept on expansion rows" becomes a format
  rule: every status-role property is used that way. No combination of columns should switch on
  hidden semantics.
- **NDC:** drop the `active` string literal, which copies `concept.active` and is an old
  provider's habit **(c)**. If `$lookup` must still list `active`, make it a catalog row whose
  values are derived from `concept.active` (see 2.4, `source`).
- **notSelectable becomes a concept column** (`concept.not_selectable`, FHIR's word), next to
  `active`, rather than a literal that happens to be named `notSelectable`. The Rust reader already
  treats the name `notSelectable` specially in about six places (`engine/lookup.rs`,
  `catalog/selection.rs`) [C]. Writers: MMS, ICF, FND.

### 2.3 Names: displays, synonyms, FSNs, languages

[Q] item statistics.

| system | display | other designations | FSN | English tag | preferred flag | rank |
|---|---|---|---|---|---|---|
| SCT | derived from `displayContexts` (refsets) | Synonym use, active and inactive | use FSN, role `fsn` | `en` | set | set (derived) |
| LNC | LONG_COMMON_NAME en-US (preferred) | 7 uses; RELATEDNAMES2 reported as a property; role `name` on 3 uses ("text accepted as a display") | – | `en-US` (and 21 others) | LCN en-US only | set |
| RXN | derived (the first non-SY atom by PSN, ET, TMSY) [C] | 23 TTY uses; the uses are then **dropped** on output (`designationUses = "drop"`) | – | `en-US` | 0 everywhere | NULL |
| MMS/ICF/FND | the title = an item with **no use and preferred = 1**, one per language; turned into the use `preferredForLanguage` by a behaviour key | indexTerm, inclusion, codingNote, … | use `fullySpecifiedName`, **role NULL** | `en` | titles only | NULL |
| NDC, OMOP | one item, no use, preferred 1 (= the display) | – | – | `en` | 1 | NULL |
| UNII | concept.display; items have no use and preferred 0, and one of them equals the display (`plainDesignationIsDisplay`) | – | – | `en` | 0 | NULL |
| CPT | items with no use; the type is the **item literal `designationType`** (6 values), listed again through `lookupDesignationCode` | – | – | `en` | some 1 | NULL |

Every file's display is reported as `en-US` (`displayLanguage`), while the items of 7 systems are
tagged `en`.

Definitions:
- SCT stores them as kind 1 with the Definition use.
- MMS/ICF/FND store kind 1 without a use, **plus** `longDefinition` as a *kind 0 term* with a use.
- CPT stores kind 1 without a use, preferred.

Proposal:
- **Designation type is always an `item_use` row.** CPT's `designationType` values become six
  `item_use` rows; this is **(b)**. `lookupDesignationCode` goes. The `$lookup` shape it produces
  (a `designation` parameter with a `code` part) is an old provider's habit **(c)**. If parity is
  required, it becomes a value of the per-use `listed_as` column below, not a system key.
- **How a use is shown is a column on the use.** Add `item_use.listed_as`: `use` (default, a
  designation with this use), `plain` (a designation without a use: RXN's TTYs, replacing
  `designationUses = "drop"`), or `property` (reported as a property named `reported_as`: LNC
  RELATEDNAMES2). Today `reported_as` already lives on the use; `designationUses` is the same kind
  of fact moved up to system level.
- **`preferredForLanguage` becomes data.** The importer writes an `item_use` row
  (`http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra` `preferredForLanguage`) and puts
  ICD-11's titles, and the display items of NDC, OMOP and CPT, under it. UNII has no
  `preferred = 1` item, so the key does nothing there today. The key goes; this is **(b)**. The
  Rust reader also reads this key with a second meaning (`keep_designation_use:
  behaviour.preferred_for_language`, `format1.rs` ~1453) [C]. That is a mechanism, not a meaning.
- **Roles describe the name.** `role` values should say what the name is: `fsn`, `synonym`,
  `definition`, `display-ok`. ICD-11 `fullySpecifiedName` gets `fsn` (MMS, ICF, FND). SCT's
  Definition use gets `definition`. LOINC's `name` becomes `display-ok`. A separate boolean
  `display_ok` would be cleaner still, because SCT synonyms are display-ok too.
- **Definitions are kind 1, every time.** ICD-11 `longDefinition` moves to kind 1 with its use. The
  definition that is shown is `preferred = 1`, as the `item_definition` index already assumes.
- **The display language is a column.** `behaviour.displayLanguage` becomes
  `code_system.display_language`, `en-US` in all 10 today. Alternatively, make `default_language`
  true and drop the override. Either way, the owner should decide whether ICD-11, NDC, OMOP, UNII
  and CPT displays really are `en-US` when their items are `en`.

### 2.4 Which properties `$lookup` reports, names, order, types

Today a property's appearance in `$lookup` is governed by 14 devices:
- catalog columns `report`, `reported_as`, `also_asked_as`, `true_value`, `presentation` and
  `named_links`;
- `item_use.reported_as`;
- `mapping.property_id` (ICD-11 → FND entity via `source`; OMOP → `source-concept-code`);
- `implicitMaps` keys (LOINC: 12 map names reported as properties);
- `lookupOrder`, `propertyUris` (which properties an all-properties expansion lists, and in what
  order), `declaresProperties`, `lookupDefinition`, `lookupCopyright` and `lookupDesignationCode`.

The order is stated three ways:
- **`lookupOrder` ranks**, by reported name, with a `concept` fallback rank, an `other` rank and a
  RxNorm-named `byCode` tie flag. The Rust struct field is literally `let rxn = order.by_code`
  (`facts.rs` ~2359) [C].
- **`propertyUris` order** (ICD-11).
- **Code by system URI** (ICD-11 and NDC in `engine/lookup.rs`; the NDC rule depends on whether the
  concept is a package) [C].

The six files with LOINC's ranks are the clearest case of a file stating a reader's old fallback
as if it were a fact [Q][C].

Two ways the same idea is expressed differently:
- **Mappings reported as properties.** ICD-11 and OMOP point `mapping.property_id` at a catalog
  row. LOINC instead names the property in an `implicitMaps` entry key. Same idea, two
  expressions.
- **The FHIR property code.** FHIR's property code is what the format calls `reported_as`. SCT's
  `116680003` row is reported as `parent`, while ICD-11 and LOINC simply have a `parent` row.

Value types: NDC types all 34 literals as `string`, including dates (`marketing_start_date`) and
flags (`sample`, `is_original_packager`). OMOP uses `date` and `code`; LOINC uses `string`.

Proposal:
- **Order is a catalog column.** Add `property.lookup_rank INTEGER` (NULL last), together with
  `item_use.lookup_rank` for reported uses. LOINC's 12 map keys become catalog rows of shape
  `mapping` with `value_system` set, and `mapping.property_id` points at them, which is ICD-11's
  and OMOP's way already. `lookupOrder`, its `concept` and `other` fallbacks, `propertyUris` and
  the URI-keyed sorts in `engine/lookup.rs` all go.
  - For ICD-11, the importer writes ranks 0-9 in the order `lookup.rs` hard-codes today: code,
    classificationCode, classKind, notSelectable, blockId, codeRange, source, browserUrl, parent,
    child.
  - Ties are a system key, `order.lookupTies`: `listed` (default) or `name-then-value` (RXN, was
    `byCode`).
  - NDC's package-before-product rule needs one more fact: a `literal.group_id` or source order per
    concept. This is open; the importer knows the order.
- **Reporting is two columns, one per context.** Split `report` into `lookup_report`
  (`default` | `named` | `never`) and `expansion_report` (`never` | `asked` | `always`). This
  absorbs `propertyUris` (ICD-11: the four rows are `asked`, the rest `never`) and `report =
  'always'` (classificationCode). `named_links` becomes `links_lookup_report = 'named'`, since it
  is the same idea for the link half of a `both` property. Today it is named after a mechanism
  ("links read only where named").
- **`code` is the FHIR property code.** SCT's is-a row becomes `code = 'parent'` with
  `concept_id` pointing at 116680003; that column already exists to say "the concept that defines
  it". `reported_as` then goes. `also_asked_as` stays (rename it `aliases` if the identifier
  `aliases` key goes, see 2.7).
- **Derived properties name their source.** Add `property.source` (`concept.code`,
  `concept.display`, `concept.active`, `identifier:<scheme>`) for catalog rows whose values copy a
  column. ICD-11 `code` copies `concept.code`; `classificationCode` copies the `shortCode`
  identifier values [Q]; NDC `description` copies the display and `active` copies
  `concept.active`. Today these are copied rows, which gives two sources of truth.
- **NDC types its values:** `date` for dates, `boolean` for flags.
- **`lookupDefinition` becomes `lookup.definition`**, an enum `text` | `none`. SCT `none` is
  **(c)** unless parity is wanted. **`lookupCopyright` becomes `lookup.copyright`**, a boolean,
  which is **(a)**: LOINC has the same situation (a system-wide copyright) and could set it.
  **`declaresProperties`** is **(c)**: the three original providers left out the expansion
  property declarations. Keep it as `expansion.declareProperties` only if parity with main is
  required.

### 2.5 Filters: which, operators, case

Three sources of truth [Q]:
- **`property.filterable` and `filter_ops`.** RXN 59 rows with ["=","in"]; LNC `copyright` ["="];
  CPT 2 with ["="]; SCT, LNC, MMS, NDC and OMOP leave operators NULL ("the server's rule").
- **`behaviour.filters`.** A closed list: MMS, ICF, FND, NDC, OMOP, UNII and CPT. It **contradicts**
  `filterable` in MMS/ICF/FND (9 filterable rows, 1 allowed filter) and in OMOP (2 filterable rows,
  only the virtual `domain` allowed). Some filter names are not catalog rows at all: `inactive`
  (NDC), `concept` (ICD-11), `modified` (CPT), `domain` (OMOP).
- **Code.** `edition.rs` ~1381 knows LOINC's filter names (`LIST`, `answers-for`, `answer-list`,
  `ancestor`, `child`, `AnswerList`, `copyright`, …) only when `system == LOINC`. `filters.rs`
  strips `CUI:` for RxNorm. SCT's `constraint` and `expressions` come from the grammar [C].

Case rules:
- `name_any_case` is set on RXN TTY, SAB and STY.
- `value_any_case` is set on SCT, LNC and RXN literals and nowhere else.
- The JS reader matches every literal without case regardless (README), so in JS the column
  changes nothing. Rust reads it (`filters.rs` ~1314) [C], so the two readers differ on NDC, OMOP
  and ICD-11 values.

Proposal: **a `filter` table, shaped like FHIR `CodeSystem.filter` and always present**:

```
filter(code TEXT PRIMARY KEY, description TEXT,
       operators TEXT NOT NULL,      -- JSON list of FHIR filter operators
       "values" TEXT,                -- JSON list: the only values accepted (NULL: any)
       property_id INTEGER,          -- the catalog row it reads (NULL: built-in: concept, inactive,
                                     -- code, display, or one the grammar defines)
       "where" TEXT,                 -- JSON {property code: value} that must also hold (OMOP domain)
       name_any_case INTEGER, value_any_case INTEGER, match_display INTEGER,
       selects_members INTEGER,      -- LOINC answers-for
       matches TEXT)                 -- for code 'display' + regex: 'display' | 'designations' (SCT)
```

- Every importer writes its complete list, SCT, LNC and RXN included. No filter is understood
  unless it is listed: "the server's rule for the system" disappears, and so do LOINC's
  code-resident names (as rows whose `property_id` names the catalog row and whose `code` is the
  LOINC filter name).
- `filterable`, `filter_ops`, `behaviour.filters`, `behaviour.displayRegex` and the case and
  display columns leave the property catalog.
- `default_value` stays on the property, because it is a fact about the property's values.
- The CodeSystem resource's `filter` list is generated from the table, which is FHIR alignment for
  free.
- `generalizesExcludesSelf` (SCT) contradicts FHIR (`generalizes` includes the concept itself).
  It is **(c)**, an old provider's deviation. If parity is needed, express it as a filter row
  attribute, not a system key.

### 2.6 Hierarchy

| system | expression [Q] |
|---|---|
| SCT | link 116680003, `subsumption = 1`, `reported_as` parent; `child` = `inverse_of`; `hierarchy_meaning` is-a |
| LNC | `parent`, `subsumption = 1`, `closure_from` = ancestor (PATH_TO_ROOT); `child` inverse; order via `ix_order` `hier` (README) |
| MMS/ICF/FND | `parent`, `subsumption = 1`, with FHIR concept-properties URIs; `child` inverse, `report` named; link `seq` set; `linkOrder` property-seq |
| OMOP | `Is a` and `Subsumes` links, **not** subsumption; `hierarchy_meaning` NULL |
| RXN | `isa`, `inverse_isa`, PAR and CHD links, not subsumption |
| NDC, UNII, CPT | none |

The expression is mostly consistent: one subsumption row plus an inverse. Two details differ:
- The `child` row is `named` in ICD-11 and default elsewhere.
- The parent row's `uri` is FHIR's in ICD-11, `loinc.org/property/parent` in LOINC, and the SCTID
  URI in SCT.

Whether OMOP `Is a` should be the hierarchy is a fact question for the owner (main's provider has
none).

Proposal: `subsumption` and `ordered` are "at most one per file" flags, like `role = 'status'`.
Make them roles: `role = 'parent'` and `role = 'list'` (LOINC Answer). Then the contract reads
"at most one property per role", and a newcomer finds every system-wide part in one column.

### 2.7 Code case and alternate code forms

- `case_sensitive` is 1 everywhere, and codes match binary by contract [Q].
- Identifier rows [Q]:
  - MMS: 35,692 `shortCode` rows with `resolves = 1` (alias: answered with the entity id).
  - FND: the `shortCode` row exists but has **0 rows**, while `aliases.extension` is set.
  - NDC: 689,093 `code11` rows with `resolves = 2` (a code in its own right) plus 120 with
    `resolves = 0` (a shared form that lost).
  - SCT: alternate identifiers with `resolves = 0` (none in intl).
- RxNorm's `CUI:` and `AUI:` value prefixes are in code.

The system-level `behaviour.aliases` bundles three things that belong to the identifier scheme
row:
- the output parameter name (MMS/ICF `classificationCode`);
- the Coding extension URL (MMS/ICF/FND);
- the literals a concept shows when read through the alias (NDC: code-type = 11-digit, synonym =
  {code}).

Proposal **(b)**: the identifier scheme's catalog row gets `alias_parameter`, `alias_extension`
and `alias_literals` (JSON). `behaviour.aliases` goes. NDC's `code-type` and `kind` literals
repeat each other (`kind` product/package, `code-type` product/10-digit) [Q]. Keep `kind` as the
filter fact and derive the `code-type` report.

`by_target` and `by_subject` name index tables but sit among the semantic catalog columns. Rename
them `ix_in` and `ix_by_subject`, so the column names the index it controls, and document them
with the index facts.

### 2.8 Links: ordering

Link order is stated in four places:
- `linkOrder`: LNC `seq`, ICD-11 `property-seq`, OMOP `target-int`, the rest the default
  `property`.
- `property.ordered`: LNC Answer, which orders by seq inside one property.
- `ix_in.seq`: SCT children in release order.
- `ix_order` `hier`: LNC.

Per the README, the JS reader's LOINC and RxNorm adapters ignore `linkOrder` [D]. RXN link `seq` is
NULL [Q]. ICD-11 link seq is always set; LOINC's is set on about 45% [Q].

Proposal: `order.links` as JSON, using the shared order words (section 4): `property` | `stored`
(was seq) | `property-stored` (was property-seq) | `code-number` (was target-int).

### 2.9 Versions and partial versions

| system | version | algorithm | effective match [C] |
|---|---|---|---|
| SCT | edition URI …/version/20250201 | `url` (not a FHIR code) | prefix, plus partial-version resolution (the edition URI without its date) |
| LNC | 2.83 | `natural` | prefix ("2.8" matches 2.81, 2.82 and 2.83) |
| RXN | 03022026 | `date` + `versionFormat` MMDDYYYY | prefix ("0302" matches; "2026" does not) |
| MMS/ICF/FND | 2026-01 | `date` | prefix |
| NDC | 20261117 | `date` | prefix |
| OMOP | 20240716 | `date` | prefix |
| UNII | 2024-06-22 | `date` | prefix |
| CPT | 2023 | `date` | prefix |

Three names cover one behaviour. FHIR's `versionAlgorithm` (semver | integer | alpha | date |
natural) describes ordering, not partial matching, and FHIR's `date` assumes ISO-8601-like text,
which RxNorm's MMDDYYYY is not.

Proposal: split the key into two meanings.
- **`version.algorithm`** uses only FHIR codes, for ordering. SCT: `date`, applied to the trailing
  date. LNC: `natural`. RXN: none, or order by `release_date`. Others: `date`.
- **`version.match`** says how a partial version names a file: `exact` | `prefix` |
  `edition-uri` (SCT). It is `prefix` everywhere except RXN, where prefix matching on MMDDYYYY is
  meaningless: `exact`.
- `versionFormat` goes, **(b)**: `code_system.release_date` already gives RxNorm's date. Fill
  `release_date` in LNC, ICD-11, OMOP and CPT too; it is NULL there [Q].

### 2.10 Implicit value sets and concept maps

- `implicitValueSets` is a named URL grammar: SCT `snomed`, LNC `loinc`, OMOP `omop`.
- `implicitMaps`: LNC (12 maps) and OMOP (with `used`).
- SNOMED's implicit concept maps (`?fhir_cm=`, the association refsets) exist only in code
  (`catalog/edition_maps.rs`, `edition/associations.rs`, keyed on `base == SCT`) [C]. They are an
  undeclared device for the same idea.

"Replaced by" is expressed three ways:
- an SCT record (refset 900000000000526001);
- an OMOP link (`Concept replaced by`, `Concept replaces`);
- RXN does not store it [Q].

Proposal: rename to `maps.implicit` and `valueSets.implicit`. SCT declares its association maps in
`maps.implicit`, which needs a source field (`{"relation": "<refset id>"}`) besides `mapping`
rows. Pointing at records is a small addition, and it removes the `base == SCT` branch.

### 2.11 Text search

- **Algorithm by name** (`textSearch`): SCT, LNC, RXN, MMS/ICF/FND; generic for the rest.
- **Names selection** (`ix.ix_word.names`, filed as an index fact): see 1.1.
- **Ties** (`searchTieBreak`, a plain meta key): see 1.1.
- **Stemmers:** `ix.ix_word.stemmers`.

Each named algorithm also carries name and concept rules of its own: RXN "term type other than SY"
and "concepts with SUPPRESS"; SCT "active concepts" [D].

Proposal:
- `search.algorithm` (was `textSearch`).
- `search.names` (was `ix.ix_word.names`). It decides what is searchable, so it is a fact about
  the system, not about the index. Default `{"items": {"designations": true}}`, the value 5
  systems write. `conceptsWith` is dropped in favour of `concept.listed`.
- `order.searchTies` (was `searchTieBreak`).
- `ix.ix_word.stemmers` and `ix.ix_word.format` stay as index facts.
- Each named algorithm's documentation says which of its rules could move into `search.names`.
  For RXN, "not SY" looks expressible as `excludeUses: ["SY"]` [D, inferred; check
  `visit_rxnorm_names`, which includes every atom].

### 2.12 Expansion order

`expansionOrder` (`ids` | `stored` | `stored-self-first`) and `searchTieBreak` `rank` refer to the
same stored `ix_order` order with two words. MMS, ICF and FND have a stored `walk` but expand by id
[Q]. Proposal: `order.expansion` with the shared words `id` | `stored` | `stored-self-first`.

### 2.13 Copyright, titles, names

- **Copyright.** CPT puts it in `resource.copyright` and lists it through `lookupCopyright`. LNC
  has a per-concept `copyright` literal (LOINC / 3rdParty, filter only). The others have none.
- **Titles.** `code_system.title`, `resource.title` and meta `titles` (per language, ICD-11). With
  `lookupName = "title"`, `$lookup` reports the title in the requested language.
- **Names.** `code_system.name` differs from `resource.name` in SCT and ICD-11 (1.5).

Proposal:
- `titles` becomes `release.titles`, or a small table `title(language, text)` with
  `code_system.title` as the default-language row.
- The catalog id gets a column (`code_system.resource_id`).
- `resource` holds only CodeSystem fields that have no column, in the same shape for every system:
  a CodeSystem JSON, never `{id}`.
- One name.
- `lookupName` becomes `lookup.systemName`.

### 2.14 Messages

`locateMessage` (UNII), `filterLocateMessage` (LNC, OMOP) and `filterCheckMessage` (OMOP) are old
providers' wording **(c)**. If parity is required, use one object `messages` with keys `notFound`,
`notFoundInFilterCheck` and `notInFilter`.

---

## 3. Device decisions (single-system keys)

Categories: (a) a general concept that needs a better name and should be used by others; (b) better
said by existing structure; (c) an old provider's habit.

| device | system | decision | expression | who else is in the same situation |
|---|---|---|---|---|
| `domain` | RXN | **b** | `concept.listed` + id range | none today; any system that keeps retired codes only for lookup |
| `ix.ix_word.names.conceptsWith` | RXN | **b** | `concept.listed` | |
| `deprecatedStatus` | RXN | **b** | `value_info.deprecated` on the status values | LNC (DEPRECATED), OMOP (invalid-reason D/U) |
| `designationUses` | RXN | **b** | `item_use.listed_as = 'plain'` | |
| `distinctDesignationTexts` | RXN | **a** | `designations.repeats` (below) | ICD-11, UNII, LNC |
| `versionFormat` | RXN | **b** | `code_system.release_date` | |
| `wildcard` on RELA rows | RXN | **b**/(c) | a union or role; `wildcard` is an ECL flag | |
| `wholeActiveOnly` | SCT | **a** | `select.wholeSystem = 'active'` | |
| `generalizesExcludesSelf` | SCT | **c** (against FHIR) | a filter row attribute if parity is needed | |
| `displayRegex` | SCT | **b** | `filter` row `display` `matches` | |
| `lookupDefinition` | SCT | **a**/(c) | `lookup.definition` enum | |
| `named_links` | SCT | **a** | `links_lookup_report` | |
| `reported_as`, `true_value` | SCT | **b** | `code` = FHIR code, `concept_id`; `true_value` stays (FHIR boolean views of a coded value are general) | |
| `expansionLimit` | CPT | **a** | `select.maxCodes` | |
| `lookupCopyright` | CPT | **a** | `lookup.copyright` | LNC |
| `lookupDesignationCode` | CPT | **b** + **c** | `item_use` rows; output shape via `listed_as` if needed | |
| `plainDesignationIsDisplay` | UNII | **a** | `designations.repeats` | |
| `locateMessage` etc. | UNII, LNC, OMOP | **c** | `messages` object if kept | |
| `keepDuplicateDesignations` | ICD-11 | **a** | `designations.repeats` | |
| `propertyUris` | ICD-11 | **b** | `property.uri` (already there) + `expansion_report` + `lookup_rank` | |
| `titles` | ICD-11 | **a** | `release.titles` | any multilingual system |
| `aliases` | ICD-11, NDC | **b** | identifier scheme row columns | |
| `preferredForLanguage` | 7 systems | **b** | an `item_use` row | |
| `lookupOrder` (LOINC copy) | CPT, ICD-11, NDC, UNII | **c**, a bug | `property.lookup_rank` | |
| `declaresProperties` | SCT, LNC, RXN | **c** | `expansion.declareProperties` if parity | |
| `unknownCodeVersion` | none | remove or document | | |

The four repeat-dropping keys merge into one enum, **`designations.repeats`**:

| value | meaning | was | systems |
|---|---|---|---|
| `drop-first-display-repeat` | default: the first designation whose text equals the display is not listed again | `displayDesignation = "first"` | RXN, and everyone by default |
| `keep` | every designation, equal texts too | `displayDesignation = "distinct"`; `keepDuplicateDesignations = true` | LNC, MMS/ICF/FND |
| `drop-useless-display-repeats` | a designation with no use that equals the display is the display | `plainDesignationIsDisplay` | UNII |
| `distinct-texts` | each text once | `distinctDesignationTexts` | RXN (together with the display rule) |

Two keys sit alongside it:
- **`designations.displayRow`:** `listed` (default) or `omitted`. SCT was `displayDesignation =
  "none"`.
- **`designations.inactive`:** `omit`, `marked` (was `status`) or `plain`.

Caveat [D]: per the README, `keepDuplicateDesignations` acts on expansion rows and
`displayDesignation` on `$lookup`. Before merging, confirm by code whether each key acts in both
contexts. If not, use one `repeats` key per context (`lookup.designationRepeats`,
`expansion.designationRepeats`) with the same values.

---

## 4. Conventions, and the renamed vocabulary

### 4.1 Conventions

1. **Put a fact on what it is about.**
   - Per concept: a `concept` column, with an id-range contract where readers want a bitmap
     (`active`, `listed`, `not_selectable`).
   - Per property: a catalog column. Per filter: a `filter` row. Per use: an `item_use` column.
   - Per status value: `value_info` columns. Per identifier scheme: that scheme's catalog row.
   - Only facts about the whole system go in `meta`.
2. **Group meta keys by what they govern.** Drop `behaviour.`. Use `select.*` (what selections
   hold), `lookup.*`, `expansion.*`, `designations.*`, `order.*`, `search.*`, `version.*`,
   `maps.*`, `valueSets.*`, `codes.*` (grammar), `release.*` (SNOMED module and edition facts,
   titles), `messages`, plus `ix.*` (index facts only) and `provenance.*`. `format`, `requires`
   and `integrity` keep their names. **Every meta value is JSON**, including today's plain-text
   `linkOrder` and `searchTieBreak`.
3. **Name the meaning, not the mechanism or a source field.** No key names a source column
   (`SUPPRESS`), an internal reader path (`named_links`, `by_target`) or an output code
   (`preferredForLanguage`). If a word collides with a source term, pick another word: `domain`
   is also an OMOP property and an OMOP filter name.
4. **Booleans state a condition of the system, are positive, and default to false**, so an absent
   key means "nothing special". When the natural default would be true, use an enum instead
   (`lookup.definition: text | none`).
5. **Use an enum when there are more than two states, or when the two states are not on and off.**
   Enum words come from **one shared list** (4.2), and the same word means the same thing in every
   key.
6. **Use FHIR's word when FHIR defines the concept**, and FHIR's semantics with it (section 5).
   Where the format needs more, add a separate key next to the FHIR one; never reinterpret FHIR's.
7. **A default is the plain FHIR behaviour**, never the habit of the first system written. A value
   that every file writes becomes the default (`search.names`, display language) or a column.
8. **"At most one per file" parts are roles:** `role` ∈ {`parent`, `list`, `status`, `language`}.
9. **A setting used by one system is acceptable only if its definition would make sense for an
   eleventh system.** Name it so, and list in the doc which systems are in the same situation.

### 4.2 Shared enum words

| word | meaning | used by |
|---|---|---|
| `id` | concept id order | `order.expansion`, `order.searchTies` |
| `stored` | the stored order (`ix_order` rank, or `link.seq` for links) | `order.expansion`, `order.links`, `order.searchTies` |
| `code` | the code as binary text | `order.searchTies` |
| `code-number` | a numeric code compared as a number (length, then text) | `order.searchTies` (was code-length), `order.links` (was target-int) |
| `display` | the display | `order.searchTies` |
| `property` | by property, group, target code | `order.links` |
| `omit` / `marked` / `plain` | how something inactive is listed | `designations.inactive` |
| `named` / `never` / `default` / `always` / `asked` | when something is reported | `lookup_report`, `expansion_report`, `links_lookup_report` |

### 4.3 The vocabulary, old → new

Meta / system-wide:

| old | new | shape | SCT | LNC | RXN | MMS/ICF | FND | NDC | OMOP | UNII | CPT |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `format`, `requires`, `integrity` | unchanged | | | | | | | | | | |
| `languages` | `languages` | JSON list | ["en"] | 22 | ["en-US"] | [en,es,fr] | = | ["en"] | ["en"] | ["en"] | ["en"] |
| `edition`, `moduleDependencies`, `displayContexts` | `release.edition`, `release.moduleDependencies`, `designations.displayContexts` | as now | set | · | · | · | · | · | · | · | · |
| `titles` | `release.titles` | {lang: text} | · | · | · | 3 langs | 3 langs | · | · | · | · |
| `propertyUris` | removed (`property.uri`, `expansion_report`, `lookup_rank`) | | | | | | | | | | |
| `derived-by-importer` | `ix.derivedByImporter` | JSON | as now | as now | **[rank, ids]** (missing today) | [walk] | [walk] | as now | [walk] | [walk] | [walk] |
| `linkOrder` | `order.links` | "property" \| "stored" \| "property-stored" \| "code-number" | · | "stored" | · | "property-stored" | = | · | "code-number" | · | · |
| `searchTieBreak` | `order.searchTies` | "id" \| "stored" \| "code" \| "code-number" \| "display" | "code-number" | "display" | "code" | "stored" | = | "code" | "code" | "code" | "code" |
| `behaviour.expansionOrder` | `order.expansion` | "id" \| "stored" \| "stored-self-first" | "stored-self-first" | "stored" | "stored" | · | · | "stored" | · | · | · |
| `behaviour.lookupOrder` | `property.lookup_rank`, `item_use.lookup_rank`, `order.lookupTies` ("listed" \| "name-then-value") | columns + enum | ranks on 6 rows | ranks on ~20 rows + 12 map rows | ranks on TTY, STY, SAB; ties "name-then-value" | ranks 0-9 (from `lookup.rs`) | = | ranks from `lookup.rs` HEAD/PACKAGE/PRODUCT | ranks on 11 rows | · | · |
| `ix.ix_word.names` | `search.names` | JSON, no `conceptsWith`; default `{"items":{"designations":true}}` | as now | as now | {items {designations, language en}} | as now | = | · (default) | · | · | · |
| `ix.ix_word.format`, `.stemmers`, `ix.ix_order.*.reached` | unchanged (index facts) | | | | | | | | | | |
| `behaviour.textSearch` | `search.algorithm` | name | "snomed" | "loinc" | "rxnorm" | "icd11" | = | · | · | · | · |
| `behaviour.grammar` | `codes.grammar` | name | "snomed" | · | · | "icd11" | · | · | · | · | "cpt" |
| `behaviour.domain` | `concept.listed` + `code_system.listed_count` | column | all 1 | all 1 | 0 on 108,388 archived | all 1 | all 1 | all 1 | all 1 | all 1 | all 1 |
| `behaviour.wholeActiveOnly` + `wholeSystem` | `select.wholeSystem` | "all" \| "active" \| "empty" \| "refuse" | "active" | · | · | · | · | · | "refuse" | "empty" | · |
| `behaviour.expansionLimit` | `select.maxCodes` | int ≥ 0 | · | · | · | · | · | · | · | · | 1000 |
| `behaviour.filters`, `displayRegex`, `generalizesExcludesSelf` | `filter` table | rows | full list (incl. display `matches` designations) | full list (LOINC names) | 59+ rows | concept is-a, descendent-of | = | inactive, kind, category, code-type | domain (where standard-concept = S) | none | kind, modifier, modified |
| `behaviour.lookupName` | `lookup.systemName` | "name" \| "title" | · | "title" | · | "title" | "title" | · | "title" | · | · |
| `behaviour.lookupDefinition` | `lookup.definition` | "text" \| "none" | "none" | · | · | · | · | · | · | · | · |
| `behaviour.lookupCopyright` | `lookup.copyright` | bool | · | (candidate) | · | · | · | · | · | · | true |
| `behaviour.lookupDesignationCode` | `item_use` rows (+ `listed_as` if parity) | rows | · | · | · | · | · | · | · | · | 6 use rows |
| `behaviour.declaresProperties` | `expansion.declareProperties` (or removed) | bool, default true | false | false | false | · | · | · | · | · | · |
| `behaviour.displayDesignation` | `designations.displayRow` + `designations.repeats` | enums | "omitted" | repeats "keep" | · | | | | | | |
| `behaviour.distinctDesignationTexts` | `designations.repeats` | enum | | | "distinct-texts" | | | | | | |
| `behaviour.keepDuplicateDesignations` | `designations.repeats` | enum | | | | "keep" | "keep" | | | | |
| `behaviour.plainDesignationIsDisplay` | `designations.repeats` | enum | | | | | | | | "drop-useless-display-repeats" | |
| `behaviour.inactiveDesignations` | `designations.inactive` | "omit" \| "marked" \| "plain" | "marked" | · | "plain" | · | · | · | · | · | · |
| `behaviour.designationUses` | `item_use.listed_as` | column | · | RELATEDNAMES2 "property" | all TTY "plain" | · | · | · | · | · | · |
| `behaviour.preferredForLanguage` | an `item_use` row (hl7TermMaintInfra preferredForLanguage) | data | · | · | · | titles under it | = | display item | display item | (no preferred item) | preferred items |
| `behaviour.displayLanguage` | `code_system.display_language` | column | en-US | en-US | en-US | en-US | en-US | en-US | en-US | en-US | en-US |
| `behaviour.versionAlgorithm` | `version.algorithm` (FHIR codes) + `version.match` | code + "exact" \| "prefix" \| "edition-uri" | date / edition-uri | natural / prefix | · / exact | date / prefix | = | date / prefix | date / prefix | date / prefix | date / prefix |
| `behaviour.versionFormat` | removed (`release_date`) | | | | | | | | | | |
| `behaviour.deprecatedStatus` | `value_info.inactive`, `.deprecated` | columns | · | STATUS values | status values | · | · | · | invalid-reason values | · | · |
| `behaviour.aliases` | identifier row `alias_parameter`, `alias_extension`, `alias_literals` | columns | · | · | · | shortCode: param + ext | shortCode: ext | code11: literals | · | · | · |
| `behaviour.implicitValueSets` | `valueSets.implicit` | name | "snomed" | "loinc" | · | · | · | · | "omop" | · | · |
| `behaviour.implicitMaps` | `maps.implicit` (+ catalog rows of shape `mapping`) | JSON | association refsets (new) | 12 maps | · | · | · | · | 11 + `used` | · | · |
| `behaviour.locateMessage`, `filterLocateMessage`, `filterCheckMessage` | `messages` | {notFound, notFoundInFilterCheck, notInFilter} | · | filter-check | · | · | · | · | both | notFound | · |
| `behaviour.unknownCodeVersion` | removed | | | | | | | | | | |

Columns:

| old | new | notes |
|---|---|---|
| `concept.active` | unchanged | FHIR `inactive` = not active |
| (new) | `concept.listed`, `code_system.listed_count` | replaces `domain` and `conceptsWith` |
| `notSelectable` literal | `concept.not_selectable` | FHIR's word; MMS, ICF, FND |
| `property.subsumption`, `.ordered` | `role = 'parent'`, `role = 'list'` | "at most one per role" |
| `property.reported_as` | removed; `code` = FHIR property code, `concept_id` = the defining concept | SCT `parent`, `sufficientlyDefined` |
| `property.also_asked_as` | `property.aliases` | |
| `property.report` | `lookup_report`, `expansion_report` | shared words |
| `property.named_links` | `links_lookup_report` | |
| `property.filterable`, `filter_ops`, `name_any_case`, `value_any_case`, `match_display`, `selects_members` | `filter` table | |
| `property.by_target`, `by_subject` | `ix_in`, `ix_by_subject` | named after the index they control |
| (new) | `property.lookup_rank`, `property.source` | order; derived values |
| `property.true_value`, `presentation`, `default_value`, `value_system`, `fields`, `inverse_of`, `closure_from`, `refinable`, `wildcard`, `concept_id`, `fhir_type`, `uri` | unchanged | `wildcard` only where an ECL grammar exists |
| `item_use.reported_as` | stays (the property name), with `listed_as` = 'property' | |
| `item_use.role` | `fsn` \| `synonym` \| `definition` \| `display-ok` | ICD-11 fullySpecifiedName gets `fsn` |
| (new) | `item_use.listed_as`, `item_use.lookup_rank` | |
| `value_label` | `value_info(property_id, value, display, inactive, deprecated)` | |
| `code_system.compositional` | NOT NULL 0/1 | NULL in 5 systems today |
| `code_system.resource` | `resource_id` column + a CodeSystem JSON of the remaining fields, the same shape everywhere | |

---

## 5. FHIR alignment

| FHIR concept | format today | uses FHIR's word? | semantics? | recommendation |
|---|---|---|---|---|
| `concept.property inactive` | `concept.active` | no (inverse), which is fine | yes | keep; doc: `inactive` = not `active` |
| `status` | `role = 'status'` literal (LNC, RXN); NDC/OMOP not marked | partly | the meaning of a value lives in `deprecatedStatus` (RXN only) and in importer rules | status role everywhere a source has a status; `value_info.inactive` / `.deprecated` |
| `deprecated` / `deprecationDate` | `deprecatedStatus` (RXN), with no date | no | boolean only | `value_info.deprecated`; a date if a source gives one (SCT inactivation effectiveTime) |
| `notSelectable` | an ICD-11 literal with FHIR's URI; the reader matches the name | yes (by name) | yes | `concept.not_selectable`, so a reader does not need to know a property name |
| `parent` / `child` | SCT via `reported_as`, others as rows | yes | yes | `code = 'parent'` everywhere; `role = 'parent'` |
| `CodeSystem.property` (code, uri, type) | catalog `code`, `uri`, `fhir_type` | mostly; `reported_as` is FHIR's code | NDC types everything as string; NDC, OMOP and CPT have no uri | `code` = FHIR code; NDC types; uris where they exist |
| `CodeSystem.filter` (code, operator, value) | `behaviour.filters` (with `values` as a list), `filter_ops` | partly | split three ways | the `filter` table, always complete |
| `designation.use` | `item_use` Coding | yes | `preferredForLanguage` is synthesised by a key; RXN uses are dropped by a key | `item_use` rows; `listed_as` |
| `versionAlgorithm` | `url` (not FHIR), `date` used for non-ISO versions, and every value means prefix | partly | no | FHIR codes for ordering; `version.match` separately |
| `hierarchyMeaning` | column | yes | yes | keep; set NULL consistently where no hierarchy exists (done) |
| `caseSensitive` | column, 1 everywhere | yes | matching is binary by contract anyway | keep; decide per system whether LNC and ICD-11 should be insensitive [not verified against the official resources] |
| `compositional` | column, NULL or 0 | yes | | NOT NULL |
| `generalizes` operator | SCT excludes the concept itself | FHIR word | **against FHIR** | follow FHIR; any parity deviation goes on a filter row |
| `content`, `name`, `title` | columns + `resource` | yes | the name is duplicated with different values | one name; `resource` without duplicated fields |

---

## 6. Other file-level findings

- RXN's `ix_order` `rank`/`ids` are importer-written but not listed in `derived-by-importer` [Q].
  The current JS importer writes the key (`import-rxnorm-v2.module.js:320`) [C], so this file
  predates that change. An index rebuild may not keep these rows.
- FND sets `behaviour.aliases.extension`, but its `shortCode` scheme has no identifier rows [Q].
- In MMS, `notSelectable` coincides exactly with classKind ∈ {block, chapter, window} [Q]; one of
  the two is derivable.
- The Rust reader still branches on the system URI in about 90 places (`grep` over `src/`) [C]. The
  ones that touch this vocabulary:
  - the `$lookup` property order for ICD-11 and NDC;
  - LOINC filter names;
  - the RxNorm `CUI:` prefix;
  - `rxnorm_expansion_status`;
  - `supports_flat_expansion` (LOINC, SCT, RXN);
  - SCT implicit maps.

  Each is a candidate for a row or column above.
- The README's "How filters and ECL find their rows" and `closure_from` comments say OMOP uses
  `closure_from`; the OMOP file does not [Q].

---

## 7. What was verified and how

- **By query [Q]:**
  - every count and value in sections 1.3, 1.4 and 1.5;
  - RxNorm active / obsolete / archived counts and their SUPPRESS, status and item.active pattern;
  - LOINC STATUS × active;
  - NDC `active` literal = `concept.active`, and the kind / code-type pairs;
  - NDC identifier resolves counts;
  - OMOP invalid-reason with all concepts active;
  - ICD-11 classKind × notSelectable × residual, and the shortCode count;
  - item kind/use/language/preferred/rank distributions for every system;
  - CPT designation types stored as an item literal;
  - `ix_order` names per file;
  - link.seq coverage;
  - mapping rows and their `property_id`;
  - FND with 0 identifier rows;
  - RXN lacking `derived-by-importer`;
  - SCT refset records;
  - that the behaviour/order meta is the same across all files of one system (hash per file).
- **By code [C]:**
  - the LOINC-rank copy in the Rust importers (`icd11.rs:954`, `ndc.rs:650`, `cpt.rs:344`,
    `unii.rs:215`);
  - the URI-keyed `$lookup` sorts (`engine/lookup.rs` ~589-660);
  - `version_matches_by_algorithm` (prefix for everything but semver and integer);
  - the `Behaviour` struct and `KNOWN_KEYS` (including the undocumented `unknownCodeVersion`);
  - `rxnorm_expansion_status` keyed on `role = status` with `report = never`;
  - `keep_designation_use` taken from `preferredForLanguage`;
  - `value_any_case` read in `filters.rs`;
  - the LOINC filter names under `system == LOINC`;
  - SNOMED implicit maps in code;
  - the JS `cs-loinc.js` (only DISCOURAGED inactive, `isDeprecated` false), `cs-rxnorm.js`,
    `cs-omop.js`, `cs-ndc.js` and `cs-icd11.js` status methods;
  - the RxNorm importer's use of `wildcard`.
- **From the docs only [D]:**
  - what each key does in the reader where I did not trace it (the exact scope of
    `displayDesignation` against `keepDuplicateDesignations`, the `snomed` and `rxnorm` search
    algorithms' hidden rules);
  - that the JS reader matches literals without case;
  - that `linkOrder` is ignored by the JS LOINC and RxNorm adapters.
- **Not checked:**
  - whether LOINC and ICD-11 official CodeSystem resources declare `caseSensitive` false;
  - whether moving each parity device (messages, `declaresProperties`, `generalizesExcludesSelf`,
    LOINC DEPRECATED as active) would change answers that the benchmarks compare against main.

  The proposals keep every current answer reachable as data, so the owner can make those changes
  one at a time.
