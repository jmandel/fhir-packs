# tx-terminology/1: hidden and implicit mechanisms

Read-only review of the format as built on JS `sqlite-v2-format-round2` (checkout
`task204/js`, HEAD be5ca218) and Rust `~/hobby/fhirsmith-next` (HEAD fac03c5), against the dumps in
`task206/dumps/` and read-only queries on the matching files in `editions-t1r2/`.

Paths: JS lines are relative to `task204/js/`, Rust lines to `~/hobby/fhirsmith-next/`.
**[code]** = I read the line. **[data]** = I queried the file (`sqlite3 -readonly`). **[inferred]**
= a conclusion from comments, docs or naming that I did not trace end to end.

Note on the dumps: every dump's `code_system` section failed (`no such column: url`; the
column is `uri`), and the SNOMED CT dump lists only 60 of the file's 169 catalog rows. I read
`code_system` and the rest of the SNOMED CT catalog from the files directly.

---

## 0. The pattern in one paragraph

Most `behaviour.*` keys and many catalog columns are not facts about a terminology. They are
switches whose meaning is "answer the way provider X answered", named after where the
behaviour showed up (a designation list, a search tie, a lookup order) instead of after the
fact behind it. So the format has **several spellings of one idea**, and some **ideas with no
spelling** that live in code under a system test or a literal code (`"SY"`, `"STATUS"`,
`"TTY"`, `"DEPRECATED"`). Seven mechanisms decide "which concepts are listed or found". Four
decide "which designations are shown". Three spell "codes compare as numbers". Two decide "is
this expansion closed". The same key also means different things in the two readers. The
worst cases (section 11a) would make a newcomer write a wrong importer for a new terminology,
because the key's name points to the wrong fact.

---

## 1. Concept membership and listing: seven mechanisms for one idea

The idea: which concepts an unfiltered enumeration lists, which a filter or search can
return, and which are only there for history and `$lookup`.

| mechanism | who sets it | what it does |
|---|---|---|
| `behaviour.domain = "SUPPRESS"` | RxNorm | answers select only concepts with a row of property SUPPRESS |
| `ix.ix_word.names.items.conceptsWith = "SUPPRESS"` | RxNorm | search names only from concepts with a SUPPRESS row |
| hidden `TTY != 'SY'` rule | RxNorm, in code | whole-system text search finds only concepts with a non-SY TTY literal |
| `behaviour.wholeActiveOnly = true` | SNOMED CT | whole-system include and walk roots: active concepts only |
| `textSearch = "snomed"` (part of it) | SNOMED CT | text search returns active concepts only |
| `ix.ix_word.names.items.active = true` | SNOMED CT | search names: active items only |
| `behaviour.wholeSystem = "empty" / "refuse"` | UNII / OMOP | a whole-system include lists nothing, or is refused |
| `dialect.name === 'loinc'` in `_roots` | LOINC, in JS code | walk roots are every concept |

### 1.1 `behaviour.domain` + `conceptsWith` (the example the owner raised)

- Values: RxNorm `"SUPPRESS"`. No other system sets it.
- Data **[data]**: `rxnorm-03022026.db` has 336,430 concepts, 128,902 active, and 228,042 with
  a SUPPRESS literal (values N 124,919, E 3,983, O 99,140). The `status` literal holds
  `obsolete` 99,140 and `archived` 108,388. So 228,042 = active + obsolete. The domain is
  exactly "status is not `archived`".
- The SUPPRESS catalog row is `report = 'never'` and `filterable = 0` **[data]**. The property
  is never shown and never filterable. Its only job is to mark membership. Its values are
  never read.
- Code: JS `store.js:541-545` (`domain()` = the kind-6 has-property set),
  `engine/compile.js:123` (whole include), `provider.js:612-616` (`_roots`), `provider.js:1362`,
  `text-index.js:632-645`. Rust `src/edition.rs:1398-1415` (`domain_ids`),
  `src/edition/search.rs:1124-1131`. Names: JS `text-index.js:145,152-166`
  (`conceptsWithProperty`), Rust `src/edition/format1.rs:1546-1575` **[code]**.
- Importer **[code]**: `crates/tx-import/src/importers/rxnorm.rs:690-694` writes a SUPPRESS
  literal for every RXNCONSO atom whose SUPPRESS column is non-empty. RRF always fills that
  column, so in practice every RXNCONSO concept gets one. `rxnorm.rs:338-345` makes a concept
  inactive when its display atom's SUPPRESS is `O`. `rxnorm.rs:1085-1095` derives `status` from
  "has an active SUPPRESS literal".
- What is hidden: membership is inferred from the presence of a property that is about
  something else (suppressibility). It works only because RRF never leaves the column empty. A
  newcomer reading `domain = "SUPPRESS"` would think suppressed concepts are excluded. The
  same fact is also written twice: once as `domain` (for answers) and once as `conceptsWith`
  (for search names).
- Replacement: state the concept's status directly and say which statuses are listed (§2). For
  RxNorm: concept status `current` / `obsolete` / `archived`, with `archived` marked "not
  listed". Delete `domain`, `conceptsWith`, and the SUPPRESS row (or keep SUPPRESS as an
  ordinary atom-level literal if anyone wants to filter on it).

### 1.2 The RxNorm `TTY != SY` search eligibility (no key at all)

- JS `text-index.js:632-645` (`rxSearchable`) and Rust `src/edition.rs:1422-1445`
  (`rx_searchable`) both name the property `TTY` and the value `'SY'` in code **[code]**. JS's
  own sweep (`sweep-js.md`) puts it inside the `rxnorm` algorithm. Rust facts.rs:1832 also uses
  `"SY"` in the generic `displayDesignation` rule (§3.3).
- The fact: a concept whose only RxNorm atoms are SY (synonyms) cannot be found by a
  whole-system search, even by its code.
- Replacement: a search candidate rule in data:
  `search.candidates = {"itemUses": {"exclude": ["SY"]}}` (concepts that have an item of a use
  other than SY), or fold it into listing (§2) if the owner agrees these concepts are not
  listed at all.

### 1.3 `wholeActiveOnly` (SNOMED CT)

- JS `engine/compile.js:125`, `provider.js:617-620`. Rust `src/edition.rs:1674,2056,2367,2413`
  **[code]**.
- It is a compatibility switch: cs-snomed.js's iterator yielded only active concepts. In FHIR,
  an include of the whole system covers inactive codes unless `activeOnly` is set. The key
  also overlaps with `ix.ix_order.walk.reached` (SNOMED CT's walk stops at the active count) and
  with the snomed search's active-only rule.
- Replacement: one listing fact (§2). Either SNOMED CT inactive concepts are "not listed" (the
  same shape RxNorm uses for `archived`), or delete the key and apply FHIR's rule to everyone.

### 1.4 `wholeSystem` `"empty"` (UNII) / `"refuse"` (OMOP)

- JS `engine/compile.js:120-122`, Rust `src/engine/expand.rs` (many sites), `compose.rs:2359`
  **[code]**.
- `"empty"` gives a silently wrong answer: a 154,561-concept system reports an empty
  expansion. That is what cs-unii.js did. `"refuse"` is honest (too costly / not supported).
- Replacement: delete `"empty"`. If the fact is "this system must not be enumerated whole",
  say so once: `listing.whole = "refuse"`, answered with a too-costly or not-supported issue.

### 1.5 LOINC walk roots (no key)

- JS `provider.js:612`: `if (this.dialect.name === 'loinc') return this.store.all().toArray();`
  **[code]**. R3-9 said the stored walk is the order, but JS still branches here.
- Replacement: read the stored walk for every file, or state `roots` as data. As things
  stand, every non-LOINC file gets "concepts without a parent" (`provider.js:618-621`).

---

## 2. Concept status: four overlapping places, two meanings of "status"

| place | LOINC | RxNorm | SNOMED CT | others |
|---|---|---|---|---|
| `concept.active` | 0 iff STATUS = DISCOURAGED (importer) | 0 if display atom SUPPRESS=O, or archive-only | RF2 active | source |
| `property.role = 'status'` | `STATUS` (reported, filterable) | `status` (`report='never'`, computed) | none | none |
| `property.default_value` | STATUS `NotStated` | | | |
| `behaviour.deprecatedStatus` | `[]` | `["archived"]` | | |
| code | validate.rs: LOINC `DEPRECATED` → deprecated | validate.rs:1597 RxNorm branch | | |

Findings:

- **LOINC active is a hidden mapping** **[code][data]**. JS
  `tx/importers/import-loinc-v2.module.js:290,308` (`active: st !== 'DISCOURAGED'`), Rust
  `crates/tx-import/src/importers/loinc.rs:528`. In loinc-2.83: ACTIVE 173,664 active,
  DEPRECATED 6,018 *active*, TRIAL 5,436 active, DISCOURAGED 2,224 *inactive*. A newcomer would
  expect DEPRECATED to be inactive. Nothing in the file says why it isn't.
- **`deprecatedStatus` says one thing; the code does another** **[code]**. LOINC writes `[]`
  ("never deprecated"). Rust `src/engine/validate.rs:1553-1557` still reports a LOINC concept
  with STATUS `DEPRECATED` as deprecated, by system test. `validate.rs:1588-1591` reads `STATUS`
  by system. `src/engine/expand.rs:4172` finds the status as `STATUS` when the system is
  `http://loinc.org`. `src/edition/facts.rs:2589-2592` (`add_loinc_status`) writes the name
  `STATUS`. Rust reads `deprecated_status` into `AnswerFacts` (`format1.rs:139,391`) but no site
  uses it: grep finds no reader **[code]**. So in Rust the key does nothing, and the fact it
  claims to state is decided elsewhere by URL.
- **"status" means two things** **[code][data]**. For LOINC it is the source's own reported
  attribute (ACTIVE / DEPRECATED / TRIAL / DISCOURAGED). For RxNorm it is a classification
  the importer computes (obsolete / archived), stored only on inactive concepts, never
  reported (`rxnorm.rs:1074-1083`). One column value (`role='status'`) carries both.
- **`default_value` is not applied where status is read** **[code]**. JS
  `provider.js:511-521` `getStatus` returns the literal, or `null` when the concept has no row.
  It does not return `NotStated`, and does not return `'active'` (which is what a file without
  a status property gets). An active RxNorm concept therefore has status `null`, an active
  UNII concept `'active'`. 69,924 LOINC concepts have no STATUS row **[data]**. `default_value`
  is read only by the filter compiler (`engine/compile.js:350`).
- Replacement, one shape: a small **status vocabulary** in the catalog. `concept_status(value,
  active, deprecated, listed, label)`, plus one `concept.status` column (or the `role='status'`
  literal, written for every concept). The importer writes the source's values and their
  meaning once:
  - LOINC: `ACTIVE (1,0,1)`, `TRIAL (1,0,1)`, `DEPRECATED (1,1,1)`, `DISCOURAGED (0,0,1)`,
    `NotStated (1,0,1)`. Whether DEPRECATED is active is now visible and can be argued.
  - RxNorm: `current (1,0,1)`, `obsolete (0,0,1)`, `archived (0,1,0)`. This replaces
    `domain`, `conceptsWith`, `deprecatedStatus`, and the SUPPRESS membership marker.
  - SNOMED CT: `active (1,0,1)`, `inactive (0,0,?)`. `listed=0` here would replace
    `wholeActiveOnly`, if the owner keeps that behaviour.
  - others: `active` / `inactive` from the source.

  `concept.active` stays as a derived column (the id-range contract needs it), documented as
  "`active` of the concept's status". `deprecatedStatus` and `default_value` on the status
  property go away. Whether status is *reported* stays with `property.report` on the status
  property.

---

## 3. Designations: one idea split over nine keys, with reader-specific side effects

The idea: which items are designations, which use each is reported with, whether the display
is listed among them, and how duplicates and inactive items are handled. Current keys:
`displayDesignation`, `distinctDesignationTexts`, `keepDuplicateDesignations`,
`plainDesignationIsDisplay`, `designationUses`, `preferredForLanguage`,
`inactiveDesignations`, `displayLanguage`, `lookupDesignationCode`, plus `item_use.reported_as`
and `item_use.role`.

### 3.1 `displayDesignation` (`none` SNOMED CT, `first` RxNorm and the default, `distinct` LOINC)

- JS `provider.js:553-561` **[code]**. `first` drops the first item whose text equals the
  display, whatever its use.
- Rust `src/edition/facts.rs:1816-1842` **[code]**. `first` drops the first item equal to the
  display *whose use is not `"SY"`* (line 1832). That is RxNorm's TTY code hard-coded inside a
  generic key. The README does not mention it. R3-8 in spec2.md does.
- The default `first` is RxNorm's habit (cs-rxnorm.js). The neutral FHIR behaviour is to list
  the designations as stored and leave the display to `display`.
- Replacement: no key. One universal rule: `$lookup`/expansion designations are the stored
  designations. If listing the display as a designation must stay, do it for every system
  and drop an equal-text item only when its use and language also match. The SY exception
  disappears.

### 3.2 `preferredForLanguage` has a second, undocumented meaning in Rust

- Documented meaning: a `preferred = 1` item with no use is reported with use
  `preferredForLanguage`. JS `provider.js:573-578` does exactly that **[code]**.
- Rust `src/edition/format1.rs:1453` maps the key to `keep_designation_use`, and that flag
  **also switches off the whole displayDesignation step** (`facts.rs:1818`:
  `display_first != None && !keep_designation_use`). It also changes related-name skipping
  (`facts.rs:1503`) and disables the flat fast path (`facts.rs:863`) **[code]**.
- Values: true for ICD-11 (both), NDC, OMOP, UNII, CPT. UNII has **0** preferred items
  **[data]**, and its importer says so (`unii.rs:226`: "none is preferred"). So for UNII the key
  is set only for its Rust side effect.
- Neutral check **[data]**: LOINC and SNOMED CT items all have uses, RxNorm has no preferred
  items. Applying the documented rule to every file would change nothing for them.
- Replacement: delete the key and make the documented rule universal. Anything the Rust side
  effect was reproducing should be expressed by §3.1's single rule.

### 3.3 `designationUses = "drop"` + `distinctDesignationTexts = true` (RxNorm), `keepDuplicateDesignations = true` (ICD-11)

- JS: `provider.js:575` drops uses everywhere; `store.js:834-845` dedups texts at read
  **[code]**. JS refuses `keepDuplicateDesignations` (`store.js:351`).
- Rust: drops uses **only inside the `displayDesignation == First` branch**
  (`facts.rs:1836`), so `designationUses` depends on `displayDesignation` and on
  `preferredForLanguage` **[code]**. `keepDuplicateDesignations` is applied in expansion rows
  (`src/engine/expand.rs:3943-3947`), next to a URL exception for UCUM and BCP-47.
- All three reproduce provider habits: cs-rxnorm.js reported neither TTYs nor duplicates;
  the JS server dedups expansion designations, but cs-icd11.js did not. Two keys point in
  opposite directions on one question (are duplicate texts listed?), at two different stages
  (provider read vs expansion assembly).
- Replacement: one universal rule. Designations that are equal in (text, language, use)
  collapse; designations with different uses stay. Report stored uses for everyone. RxNorm
  then reports its TTYs, which is a true fact about each atom.

### 3.4 `plainDesignationIsDisplay` (UNII)

- **[data]** All 154,561 UNII concepts have an item with no use whose text equals the
  display. The importer writes an item and the key then hides it. JS `provider.js:561`; Rust
  only in expansion rows (`expand.rs:3948`) **[code]**. The scope differs between readers: JS
  covers `$lookup` too.
- Replacement: content. The importer does not write the display as a plain item, or writes
  it with `item_use.role = 'display'` (or `preferred = 1` plus §3.1's rule). Delete the key.

### 3.5 `inactiveDesignations` (`status` SNOMED CT, `plain` RxNorm, default `omit`)

- `plain` exists because the RxNorm importer stores RXNATOMARCHIVE atoms with `active = 0`
  (177,997 inactive items **[data]**) and then asks readers to ignore that flag.
- Replacement: one rule: inactive items are listed with status inactive and checked as
  retired displays (SNOMED CT's behaviour, the only one that uses the flag as stored). If an
  archived RxNorm concept's archive atoms are its current names, the importer writes them as
  `active = 1`. The flag then says what it means.

### 3.6 `displayLanguage` vs `code_system.default_language`

- **[data]** `default_language` is `en` for ICD-11, CPT, NDC, OMOP and UNII, and `en-US` for
  SNOMED CT, LOINC and RxNorm. Every importer writes `behaviour.displayLanguage = "en-US"`.
  For three systems it repeats the column. For five it contradicts it.
- Spec R3-12 says plainly that `en-US` is "Rust's answer for every system". So it is a
  compatibility value, not a fact (ICD-11's display is not specifically US English).
- Replacement: delete the key. The display's language is `default_language`. Set that column
  to the truth for each source. If a server must answer `en-US`, that is a server choice.

### 3.7 `lookupDesignationCode = "designationType"` (CPT)

- CPT stores each designation's type as an **item literal** (`designationType`, subject kind
  `item`), not as `item.use_id` **[data]**. The key then re-lists each designation with that
  literal as its code (JS `provider.js:939-960`, Rust facts.rs) **[code]**.
- What is hidden: a designation use in disguise. It is stored off to the side so the normal
  use reporting does not show it, and a key brings it back in a provider-specific shape.
- Replacement: store the CPT type as `item_use` and let §3.3's universal rule report it.
  Delete the key. (Answers change from cs-cpt.js's shape. The owner counts that as no cost.)

### 3.8 `item_use.reported_as` (LOINC RELATEDNAMES2) and `item_use.role`

- `role` (`fsn`, `synonym`, `name`) is a good shape: a positive, named marker on content.
- JS still ignores `role='name'` for non-English LOINC displays. `provider.js:476-481`
  hard-codes `['LONG_COMMON_NAME','SHORTNAME','DisplayName']` behind
  `dialect.name === 'loinc'` **[code]**. `DisplayName` has no role **[data]**, so the role
  set and the code list disagree.
- Replacement: give `item_use` a `display_priority` (an integer), so the role order is data.
  The LOINC branch then goes.

---

## 4. Property reporting: `report`, `named_links`, closure sources, `lookupOrder`, `presentation`, `true_value`, `reported_as`, `propertyUris`, `declaresProperties`

### 4.1 `named_links` = "shape is both" (SNOMED CT)

- **[data]** In `sct-uk-20261021.db`, exactly the two shape-`both` properties (1142139005,
  1142140007) have `named_links = 1`. No International file has a `both` property. README
  line 255 states the rule.
- What is hidden: a property with two kinds of rows needs two reporting rules, so a second
  column was added to carry the second one. The real fact is that these relationship rows are
  an older encoding of values the concrete rows now carry.
- Replacement: split `both` into two catalog rows: a literal row (reported) and a link row
  (`report = 'named'`), joined by the existing `union` shape under the attribute's code for
  filtering and ECL. Delete `shape = 'both'` and `named_links`.

### 4.2 Closure sources are hidden implicitly

- JS `store.js:475` and README line 257: links of a `closure_from` source (LOINC `ancestor`)
  are left out of unnamed `$lookup`, although LOINC `ancestor` has `report` NULL **[code][data]**.
- Replacement: write `report = 'named'` on `ancestor` and drop the implicit rule.

### 4.3 `report = 'never'` used three ways

- `never` + `filterable = 1`: a filter-only property (CPT `modifier`, NDC `kind`, ICD-11
  `residual`, LOINC `copyright`). That is a clear fact.
- `never` + `filterable = 0`: a hidden marker (RxNorm SUPPRESS, RxNorm `status`). Covered in
  §1 and §2. It disappears with those fixes.
- `never` on the RxNorm `@REL` storage rows (`has_precise_ingredient@RN` ...): these exist only
  so that a union can be built. They would be better as a link `group` or a qualifier column
  on `link` (`rel`) than as pseudo-properties with `@` in their code.

### 4.4 `lookupOrder`: LOINC's ranks copied into every file

- **[data]** CPT, ICD-11 (both), NDC and UNII carry
  `{"ranks":{"CLASS":0,"COMPONENT":1,...,"STATUS":11,"RELATEDNAMES2":12},"concept":8,"other":10}`.
  None of those systems has any of these properties. UNII has no properties at all. The
  importers' comment says so: "the order the reader applied before the key"
  (`cpt.rs:344`, `unii.rs:212`). `src/package_store.rs:1669-1670` writes it for package
  content too.
- Effect: for those systems only `concept` (8) vs `other` (10) acts, which means
  "code-valued properties before others". A newcomer reading CLASS/COMPONENT in an ICD-11
  file will look for LOINC axes that do not exist.
- Interaction: the JS LOINC and RxNorm `$lookup` adapters list properties in their own coded
  order first (`provider.js:726-795` AXES array, `provider.js:830` `['TTY','STY','SAB']`), and
  `lookupOrder` then re-sorts the result (`provider.js:709`) **[code]**. The key is only part
  of the order. The rest is still code.
- Replacement: a per-property catalog column `lookup_rank` (integer, NULL = after the
  ranked ones), plus a universal tie rule (catalog order, then value). The importer of each
  system writes ranks on its own properties only. Rank 13 for LOINC map properties becomes the
  map rows' rank (§7). The JS adapters' coded orders go.

### 4.5 `presentation` written, half read

- JS applies it only in `_genericLookup`. The LOINC adapter forms CLASS / CLASSTYPE by name in
  code (`provider.js:768-781`). The SNOMED CT adapter forms its parts in code. Rust reads
  `value` and the labelled `description` part. Link parts follow each provider path (spec
  R3-12; README line 304) **[code][inferred for Rust paths]**.
- So for LOINC and SNOMED CT the column is decorative in JS. Readers cannot be checked
  against it.
- Replacement: keep the column (it is a reasonable fact: how a value is shown). Delete the
  adapters' coded forms so the column is the only source.

### 4.6 `true_value` + `reported_as` on `definitionStatusId` → `sufficientlyDefined`

- A general mechanism, "report a link as a boolean that is true when its target equals X",
  used by exactly one property **[data]**.
- Replacement: content, like `semanticTag`. The importer writes a boolean literal
  `sufficientlyDefined` (`report = 'named'`). The `definitionStatusId` link stays for filters
  and ECL, with `report = 'never'`. Delete `true_value`.
- `reported_as` on `116680003` → `parent`: JS already reports an unnamed hierarchy as `parent`
  (`provider.js:924`), so this row restates a generic rule. Harmless. Keep one of the two.

### 4.7 `propertyUris` (ICD-11) vs `property.uri` and `report='always'`

- ICD-11 writes the URIs again in meta, although the catalog already has `uri` on each row
  **[data]**. The key also restricts which properties an all-properties expansion lists, and
  in what order.
- Overlap: listing order (`lookupOrder` / proposed `lookup_rank`), listing set (`report`),
  URI (`property.uri`). Also `classificationCode` and `shortCode` share the URI
  `http://id.who.int/icd/schema/code`. The same code is stored twice: as a literal for
  reporting and as an identifier for resolving **[data]**.
- Replacement: `report = 'always'` / `lookup_rank` on the catalog rows. Delete
  `propertyUris`. One row for the classification code (the identifier, with
  `reported_as = 'classificationCode'`).

### 4.8 `declaresProperties = false` (SNOMED CT, LOINC, RxNorm)

- JS `provider.js:1461`. Rust reads it and uses it nowhere (`format1.rs:141,395`, no other
  site) **[code]**. The JS comment (`provider.js:880-889`) gives the reason: the HL7 tester sorts
  `expansion.property` by URI, and expected fixtures have none. That is a **test-fixture
  compatibility switch**.
- Replacement: delete. Declare properties for every system (FHIR-correct), or for none.

---

## 5. Ordering: four keys, three spellings of "codes as numbers"

| key | values | real content |
|---|---|---|
| `behaviour.expansionOrder` | `ids` (default), `stored`, `stored-self-first` | stored system order; plus an is-a "self first" rule |
| `searchTieBreak` (top-level meta) | `rank`, `display`, `code`, `code-length` | order of equal text-search scores |
| `linkOrder` (top-level meta) | `property`, `seq`, `property-seq`, `target-int` | order of a concept's links in `$lookup` |
| `behaviour.lookupOrder` | ranks | order of `$lookup` properties (§4.4) |
| `ix_order` `rank` / `ids` / `walk` / `active` / `hier*` | arrays | the system order itself |

Findings:

- **"Codes compare as numbers" is written three ways** **[code]**: `searchTieBreak =
  code-length` (SNOMED CT), `linkOrder = target-int` (OMOP), and `orders.js:28 byNumber`
  (SNOMED CT's stored rank). Likewise "codes as binary text" appears as `searchTieBreak = code`
  and as RxNorm's rank (`orders.js:178 byText`). For SNOMED CT and RxNorm, `searchTieBreak`
  equals `rank` order.
- **`searchTieBreak = rank` without a rank silently means concept id** **[code][data]**.
  ICD-11 writes `rank` but its `derived-by-importer` lists only `walk`. JS
  `store.js:559-567` falls back to `(id) => id`.
- **`expansionOrder = stored` bundles three behaviours in Rust** **[code]**.
  `src/edition/order.rs:25-32` `js_order()` sets `whole_walk`, `code_text` and
  `concept_rank` together. These are also gated by a server "parity profile"
  (`self.parity.expansion_order`, `src/edition.rs:2622-2625`), with a LOINC exception
  (`system != LOINC && ... total > 4096`, `edition.rs:2625,3053,3060`). So the order depends
  on the file key, a server setting, and the system URL.
- **`stored-self-first` is two facts in one value**: "use the stored order" and "an is-a
  selection lists its focus concept first". The second belongs with `generalizes` (§6.1),
  not with order.
- **`linkOrder = seq` for LOINC is ignored by JS** **[code]**: the LOINC adapter keeps its own
  order (`provider.js:752-763`, `hierarchyOrderOf` arrays `hier_start`/`hier`). README line 239
  says so.
- **LOINC's system order has no stated rule**: "the upstream importer's numbering, which only
  its importer can compute" (`orders.js:10-11`). The array is honest data, but nothing says
  what it orders by. The JS LOINC importer's comment says "sort keys by kind".
- Replacement: one **ordering** section:
  - `ix_order.rank` is *the* system order, always stored, with a meta `order.system`
    describing how it was made (`"code-numeric"`, `"code-text"`, `"source"` + one-line
    description). Readers never re-derive it.
  - Every other order is a list of sort keys over named fields. Search ties:
    `["score desc", "display collate", "system"]` for LOINC and `["score desc", "system"]`
    elsewhere. Links: `["property", "seq", "target"]` or `["target numeric", "seq",
    "property"]`. Expansions: `"system"` or `"id"`.
  - "self first for is-a" goes with the filter semantics (§6.1).
  - Put the two top-level keys under the same prefix as the rest (`order.*`). Today
    `linkOrder` and `searchTieBreak` sit outside `behaviour.*` for no stated reason.

---

## 6. Filter semantics and the remaining vocabularies in code

### 6.1 `generalizesExcludesSelf = true` (SNOMED CT): contradicts FHIR

- JS `engine/compile.js:315`, Rust `src/edition.rs:1183` **[code]**. FHIR's `generalizes`
  operator is defined as the concept's ancestors *and the concept itself*. The key reproduces
  cs-snomed.js's deviation.
- Replacement: delete. Apply FHIR's definition everywhere.

### 6.2 `displayRegex = "designations"` (SNOMED CT)

- JS `engine/compile.js:218-222` (uses `role` fsn/synonym), Rust `src/edition/filters.rs:508`
  **[code]**. Content-neutral form: "a `display` filter matches the display and the
  designations whose use has a display role". That would also cover LOINC's `name` role, so
  making it universal changes LOINC answers. The owner should decide. Either way, the rule
  should be stated through roles, not as a per-system switch.

### 6.3 The LOINC filter vocabulary is Rust's default for any file

- `src/edition.rs:1339-1343` **[code]**: with no `behaviour.filters`, SNOMED CT grammar →
  `snomed_understands`; `system == RXN` → `rxnorm_understands`; **anything else →
  `loinc_understands`**. `src/edition/filters.rs:448-478` checks hard-coded
  `LOINC_RELATIONSHIPS`, `LOINC_PROPERTIES`, `LOINC_STATUS`, and `copyright` LOINC/3rdParty.
  JS does the same by URL (`dialects.js:26-52, 294-299`). So the default for "no filters
  key" is LOINC's grammar. Today only LOINC lacks the key **[data]**, so it works by
  coincidence.
- The same lists also exist as data: LOINC writes a catalog row per relationship type
  (`KNOWN_RELATIONSHIPS`), `value_label`, and the copyright literal. The JS dialect repeats
  them.
- RxNorm: `name_any_case` is written, yet `src/edition.rs:1392-1396` and
  `src/edition/filters.rs:405` list `TTY|STY|SAB|RB|RN|RO` again by system.
- Replacement: every file states `behaviour.filters` (CodeSystem.filter), LOINC and SNOMED CT
  included. The default for absent becomes "the filterable catalog properties with their
  `filter_ops`" in both readers. What stays procedural is the *value* grammar only:
  `CUI:`/`AUI:` prefixes, `LL` vs term on `answers-for`, SCTID shape, `mapped:`.

### 6.4 `selects_members` (LOINC `answers-for`), `match_display`, `name_any_case`, `value_any_case`, `default_value`

- `selects_members` is a path in disguise: `answers-for = X` selects the Answer members of
  X's lists. JS ignores the column. The LOINC grammar does it in code
  (`dialects.js:107-114`) **[code]**. Replacement: `filter_via = 'Answer'` ("after this link,
  follow Answer"), which states the composition.
- `value_any_case`: JS matches every literal without case and ignores the column (README
  line 306) **[code]**. So the default differs between readers (JS: any case; Rust: exact).
  Replacement: make case-insensitive literal matching universal and delete the column.
  `name_any_case` likewise.
- `match_display` (LOINC links accept a part's display): a fair fact about LOINC filter
  values. Keep it.
- `default_value`: see §2.

### 6.5 Closedness: `grammar` vs `code_system.compositional` vs system URL

- **[data]** `compositional = 1` for ICD-11, SNOMED CT and CPT.
- JS: `store.notClosed = cs.compositional === 1` (`store.js:367`) **[code]**.
- Rust: `postcoordination` / `open_grammar` come from `grammar == "icd11"`
  (`format1.rs:1448-1451`). `src/catalog/selection.rs:232,1128` decide "closed" by
  `sys != ICF && sys != SCT` **[code]**. CPT's `compositional = 1` is not what Rust uses.
- Replacement: `compositional` (better named `codes_may_be_expressions`) is the one fact.
  `grammar` names only *how* to parse them.

---

## 7. Named algorithms: what each name stands for

### 7.1 `behaviour.textSearch` (`snomed`, `loinc`, `rxnorm`, `icd11`)

Decomposed from JS `text-index.js:520-808` and Rust `src/edition/search.rs:755-1131` **[code]**:

| rule | snomed | loinc | rxnorm | generic (no key) | data or procedure |
|---|---|---|---|---|---|
| candidate concepts | active only | all | domain ∩ TTY≠SY | all (domain if set) | **data** (listing §1–2; candidate rule) |
| names read | `ix.ix_word.names` | same | same | same | data (already) |
| display weight | none | display is a name (en) | none | designation = rating − 10 vs display | **data**: `display_bonus` |
| code match | SCTID numeric prefix (leading-zero rule, ≤18 digits), only digits | text prefix, both cases | same as loinc | `codeRank` over all codes | **data**: `codeMatch = "numeric-prefix" / "text-prefix"` |
| code hits placement | first, before every text hit | merged by max(score) | merged by max | merged | **data**: `codeHits = "first" / "merged"` |
| multi-word | all words in one description | best name | all words in one name | per name | **data**: `allWordsInOneName` |
| one-word shortlist | `RANK_REFINE_LIMIT` by distinct-word count (counts row), floor 10, rest unrated in concept order | — | — | — | data: `shortlist {limit, by:"wordCount", floor}` |
| score floor | 10 (shortlisted) | — | — | 1 | data |
| ties | `searchTieBreak` | same | same | same | data |
| name scoring | `TextQuery.nameRank` / `codeRank` | same | same | same | **procedural** core |

- `icd11` has **no rule** in Rust: the enum variant `Icd11` (`search.rs:52`) is never matched
  anywhere else. It is the generic search. JS refuses the name **[code]**. So ICD-11 files
  carry a name that adds nothing in one reader and blocks the file in the other.
- Search language by system: Rust `src/catalog.rs:2595-2650` uses `system == SCT` and
  `system == RXN` to pick the text-search language (the edition default for SNOMED CT; RxNorm's
  English base names, with supplements in their own language). `ix.ix_word.names.items.language`
  already says "en" for RxNorm. The SNOMED CT rule ("the edition's default language if it has
  descriptions in it") is data too.
- Replacement: one parameterised search, `search = {candidates, codeMatch, codeHits,
  allWordsInOneName, displayBonus, shortlist, floor, ties}`, with TextQuery as the only
  procedure. Whether the parameters reproduce all four rankings exactly is not proven: P9e
  said "implement only what reproduces exactly". The table shows each difference is a
  parameter, not a different scorer **[inferred from reading both implementations; no run]**.

### 7.2 `behaviour.grammar` (`snomed`, `icd11`, `cpt`)

What is data hiding inside the grammars **[code]**:
- SNOMED CT root `138875005` (`dialects.js:212-215`): derivable (the concept with no parent),
  or a meta `roots` list.
- SCTID shape `/^\d{6,18}$/` (`dialects.js:194`): a `code_pattern` regex in `code_system`.
- English dialect refset → BCP-47 tag table (`src/edition/facts.rs:2645-2655` `DIALECTS`):
  belongs on the language record relation (`property.language_tag`).
- Association refset → FHIR relationship (`src/catalog/associations.rs:22-24`): a column on
  each association record relation (`map_relationship`).
- History-profile refset lists (`src/edition/ecl/meta.rs:900-918`): data on the relations.
- SNOMED CT concept filter operators (`dialects.js:239`): `behaviour.filters`.
- Rust refuses grammar `snomed` on any URL but SNOMED CT's (`format1.rs:1356-1363`). The
  grammar is thus also tied to a URL.
- Truly procedural: compositional grammar parsing, ECL parsing and evaluation, normal forms,
  ICD-11 postcoordination validation over the stored axis records, CPT modifier parsing.

### 7.3 `behaviour.implicitValueSets` (`snomed`, `loinc`, `omop`)

- JS `provider.js:1517-1522,1637-1670` **[code]**: LOINC's URL forms, value-set names and
  descriptions ("LOINC Value Set - all LOINC codes", `LOINCValueSetFor…`,
  `LOINCAnswerList…`) are literals in code. SNOMED CT's are in `snomed.js:748+`.
- These are URL templates mapped to compose templates. That is data:
  `[{"url":"http://loinc.org/vs","include":{}},{"url":"http://loinc.org/vs/{code}","when":{"code":"^LP"},"include":{"filter":[{"property":"ancestor","op":"=","value":"{code}"}]},"name":"LOINCValueSetFor{code_}"}, ...]`.
  For SNOMED CT: `?fhir_vs`, `?fhir_vs=isa/{code}`, `?fhir_vs=refset/{code}`,
  `?fhir_vs=ecl/{ecl}` (the last hands off to the grammar). OMOP: `/ValueSet/{domain}`.
- Procedural core: template matching and substitution, plus ECL.

### 7.4 `behaviour.versionAlgorithm` (`url`, `natural`, `date`) + `versionFormat`

- FHIRsmith `library/fhir/version-utilities.js:910-929` **[code]**: `semver` compares
  semantically, `integer` compares exactly, **every other value is a prefix match**. So
  `date`, `natural` and `url` all match the same way. `url` adds partial-version
  resolution through `/version/` (SNOMED CT, `snomed.js`) and supplement applicability. `url`
  is not a FHIR version-algorithm code. `date` (RxNorm) does not compare dates. RxNorm's
  real date form is in a second key, `versionFormat = MMDDYYYY`, which JS uses only to
  describe the version (`provider.js:1622`) and Rust only to sort (`src/catalog.rs:2215`).
- Replacement: say what matters. `version.match = "exact" | "prefix" | "semver"` plus
  `version.pattern`: `MMDDYYYY`, `YYYYMMDD`, `http://snomed.info/sct/{module}/version/{date}`,
  `{major}.{minor}`. Sorting, description and partial resolution all follow from the
  pattern. FHIR's own `versionAlgorithm` code for output goes in `code_system.resource`.

### 7.5 Stemmer names

- `natural:PorterStemmer`, `snowball:german`, `none`. These name implementations, and the
  index records which one made each stem. A reader that cannot reproduce one searches
  without the index for that language. This is an acceptable procedural name. The only
  cost: one JS package's class name is now part of the format. An algorithm name with a
  reference implementation (`porter-en (natural 6.x)`) would age better.

---

## 8. Answer-shape switches that are not facts

| key | system | what it reproduces | recommendation |
|---|---|---|---|
| `locateMessage` | UNII `UNII Code '{code}' not found` | cs-unii.js's string | delete; one server message |
| `filterLocateMessage` | LOINC `Not a valid code: {code}`, OMOP | providers' strings | delete |
| `filterCheckMessage` | OMOP `Code '{code}' is not in the value set` | cs-omop.js | delete |
| `lookupDefinition = false` | SNOMED CT | cs-snomed.js not reporting text definitions | delete; or the importer marks which item is *the* definition (`item_use.role = 'definition'`) |
| `lookupName = "title"` | LOINC, ICD-11, OMOP | which `code_system` column the old provider printed | see below |
| `lookupCopyright` | CPT | cs-cpt.js | keep as data or make universal (report `resource.copyright` when present) |
| `expansionLimit = 1000` | CPT | AMA agreement | a real fact; keep (perhaps `maxExpansion`) |

- `lookupName` vs `titles` vs `code_system.name` **[data]**: `name` holds the strings old
  providers printed: "NDC Codes", "UNII Codes", "SNOMED CT International Edition" (not a
  valid FHIR `name`). `title` is sometimes NULL (CPT, UNII). `titles` (meta) exists only for
  ICD-11. Replacement: `code_system.title` (with `titles` per language) is the human name,
  and `$lookup` reports it for everyone (falling back to `name`). `name` becomes the
  FHIR-valid machine name. Delete `lookupName`.
- `aliases` `{parameter, extension, literals}` mixes three facts:
  - `parameter`/`extension` (ICD-11): FHIR answer shape for an identifier scheme. Put them on
    the identifier property's catalog row (`reported_as`, `extension_url`).
  - `literals` (NDC `{"code-type":"11-digit","synonym":"{code}"}`) is a template mini-language
    for "the 11-digit form is a code with its own property values". Replacement: store the
    11-digit forms as concepts in their own right (`resolves=2` already says they are), with
    their own `code-type` and `synonym` literals and a link to the 10-digit package.

---

## 9. Reader-dependent meaning

### 9.1 Keys or columns one reader ignores, refuses or reads differently (README plus code)

| item | JS | Rust | verified |
|---|---|---|---|
| `grammar` `icd11`, `cpt` | refuses | implements | code |
| `grammar` `snomed` | implements | refuses on a non-SCT URL | code |
| `aliases` | refuses | implements | code (store.js:352) |
| `textSearch` `icd11` | refuses | generic (no rule) | code |
| `implicitMaps.used` | refuses | implements; **also** `maps.rs:50` OMOP by URL | code |
| `implicitValueSets` `omop` | refuses | implements | code |
| `keepDuplicateDesignations` | refuses | expansion rows only | code |
| `propertyUris` | checks value only | implements | README / code |
| `deprecatedStatus` | used | parsed, no effect; LOINC by URL instead | code |
| `declaresProperties` | used | parsed, no effect | code |
| `unknownCodeVersion` | dropped | still a known key and field, no effect | code (format1.rs:125,362) |
| `preferredForLanguage` | use only | use + disables display designation | code |
| `displayDesignation` `first` | any use | not SY | code |
| `designationUses` | always | only within `first` | code |
| `plainDesignationIsDisplay` | `$lookup` and expansion | expansion rows only | code |
| `versionFormat` | describe only | sort only | code |
| `linkOrder` | generic lookup only (LOINC/RxNorm adapters ignore) | all | code / README |
| `presentation` | generic lookup only | `value` + description part | code / README |
| `value_any_case` | ignored (always any case) | obeyed | README / code |
| `selects_members` | ignored (LOINC grammar) | obeyed | README / sweep |
| `item_use.reported_as` | any | at most one per file | code (format1.rs:1524-1531) |
| identifiers with resolves 1 and 2 in one file | — | refused | code (format1.rs:1397-1402) |
| `code_system.resource.extension` | not listed | listed | sweep |
| `versionAlgorithm url` for supplements | not (library) | yes | sweep |
| `compositional` | closedness | ignored; grammar/URL decide | code |

### 9.2 Per-system branches still in the readers

**JS** (`tx/sqlite-v2`, non-comment lines) **[code]**:
- `dialects.js:294-299` `dialectFor(system)`: URL switch to three rule objects (LOINC 40-line
  vocabulary, RxNorm, SNOMED CT).
- `provider.js:476` (LOINC display uses), `:612` (LOINC roots), `:715-716` (LOINC/RxNorm
  `$lookup` adapters with coded orders `:732,830`), `:1513` (dialect pick), `:1520,1640`
  (implicit value sets by name), `:1648-1667` (LOINC VS text).
- `text-index.js:635-639` (`TTY`, `'SY'`), `:72-76` and `store.js:305` (search modes).
- `orders.js:20-22,176-178` (`orderKind` by dialect name; used by the index builder for SNOMED
  CT / RxNorm ranks).
- About 10 dispatch sites. Behind them sit the three dialect objects and two lookup adapters,
  which hold most of the per-system rules.

**Rust** **[code]**: grep for comparisons with `SCT`/`LOINC`/`RXN`/`OMOP`/`NDC`/`CPT`
constants (non-test files, `derived_probe.rs` excluded as a measurement module) finds about
**115 hits in 24 files**. The largest counts: `edition/facts.rs` 27, `catalog.rs` 16,
`engine/expand.rs` 13, `edition.rs` 10, `catalog/selection.rs` 10, `engine/validate.rs` 9. Not
every hit is a terminology rule (a few are FHIR use conventions or the SNOMED CT
language-refset algorithm, which task205's sweep classifies as procedural, row 43). But these
contradict "data, done" in the task205 sweep:
- row 58 (OMOP translates only its own concepts, "data, done" via `implicitMaps.used`):
  `src/edition/maps.rs:50` still tests `self.system == OMOP`.
- row 64 (RxNorm names in any case, "done" via `name_any_case`): `edition.rs:1392-1396`,
  `filters.rs:405`, `typed_bulk.rs:335,356` still list `TTY|SAB|STY` by name.
- row 50 / 51 (status by role): `validate.rs:1555,1590,1597`, `expand.rs:4172`,
  `facts.rs:2589` still use `LOINC`/`STATUS` and `RXN`.
- row 39 (which filters each provider understands): `edition.rs:1339-1343` defaults any other
  system to LOINC's vocabulary.
- closedness by URL: `catalog/selection.rs:232,1128` (`sys != ICF && sys != SCT`), not in
  the sweep.
- `narrowed_designation_read: system == LOINC` (`format1.rs:1454`): performance (sweep row 97).
- `lookup.rs:618` (`s == NDC`), `compose.rs:825,835` (LOINC VS URL), `compose.rs:1045`,
  `catalog/edition_maps.rs:120-325` (SNOMED CT editions): the URL grammars, procedural per
  the sweep.

The sweeps undercount Rust because they classified their own draft rows. The server layer
(`catalog*.rs`, `engine/*.rs`) holds most of the remaining hits. The JS sweep is accurate
about what remains. It lists `dialectFor`, the adapters, `rxSearchable`, `orderKind` and
roots/452, and I found nothing it misses except `provider.js:1648-1667` (VS literals).

---

## 10. Importer-side hidden work (what makes a key "work")

| importer | silent computation | key it serves |
|---|---|---|
| RxNorm | SUPPRESS literal on every RXNCONSO concept (`rxnorm.rs:690-694`); concept inactive if display atom SUPPRESS=O (`:338-345`); status obsolete/archived from SUPPRESS presence (`:1085-1095`); display chosen by TTY rank skipping SY (`:321-331`); archive atoms `active=0` | `domain`, `conceptsWith`, `deprecatedStatus`, `inactiveDesignations=plain` |
| LOINC | `active = STATUS != DISCOURAGED` (JS importer `:290,308`, Rust `loinc.rs:528`); `item.rank` = cs-loinc.js `sortLoinc` order; `ix_order` rank/ids/active/hier arrays = upstream numbering; a catalog row for every known relationship type, rows or not | status, designation order, expansion order, filter vocabulary |
| SNOMED CT | `semanticTag` from FSN (bracket rule differs from cs-snomed.js on 3/94 concepts); `item.rank` from display refsets; `concept.display` choice; walk order; normal forms | lookup, order |
| UNII | writes the display as a plain item on every concept | `plainDesignationIsDisplay` |
| CPT | designation type as an item literal instead of a use | `lookupDesignationCode` |
| all but SNOMED CT/OMOP/RxNorm | LOINC's `lookupOrder` | `lookupOrder` |
| all | `displayLanguage = en-US` regardless of `default_language` | `displayLanguage` |
| NDC | `resolves = 0` on the package that loses a shared 11-digit form | identifier resolution |

The SNOMED CT and LOINC computations are honest derived data and are documented. The RxNorm,
UNII and CPT entries are content shaped to make a compatibility key work.

---

## 11. Defaults

- `displayDesignation` default `first` = RxNorm's habit (§3.1). Neutral: designations as stored.
- `lookupOrder`: absent = no reordering, but every importer except SNOMED CT/RxNorm/OMOP
  writes LOINC's ranks (§4.4). The effective default is LOINC's.
- Filters (Rust): absent `behaviour.filters` = LOINC's vocabulary (§6.3). JS: generic.
- `value_any_case`: JS behaves as if always true, Rust false.
- `getStatus` for a file with a status property and no row: `null`. Without the property:
  `'active'`/`'inactive'` (§2).
- `searchTieBreak = rank` with no stored rank → concept id (§5).
- `lookupDefinition` default true, `declaresProperties` default true: neutral (good). The
  overriding values are compatibility switches.
- Absent vs null vs false: `behaviour.domain` (absent or null = every concept). For
  `textSearch`/`grammar`, null = generic. These are consistent. `behaviour.filters` absent
  means "generic" but `[]` means "none" (UNII) **[data]**. That is a real distinction but an
  easy one to misread. Name it (`filters: "any"` vs `[]`).

---

## 11a. Ranking: how badly each would mislead a newcomer

1. **`behaviour.domain = "SUPPRESS"` / `conceptsWith = "SUPPRESS"`**. The name points to the
   opposite of the fact (suppression vs membership). It also depends on an RRF quirk to hold.
2. **`preferredForLanguage` in Rust** silently switches off display-designation listing.
   UNII sets it with zero preferred items.
3. **LOINC `lookupOrder` ranks in CPT, ICD-11, NDC and UNII files**. These read as properties
   those systems have.
4. **`deprecatedStatus` / `role='status'` / `default_value`**: LOINC "never deprecated" in
   the file, deprecated by URL in Rust validation. DEPRECATED is active and DISCOURAGED
   inactive by a hidden importer rule. "Status" means two unrelated things.
5. **`versionAlgorithm = "date"` / `"natural"` / `"url"`**. All three are a prefix match.
   `date` does not compare dates, and the date form is in another key.
6. **`displayDesignation = first`** carries a hidden RxNorm `SY` exception in Rust and is the
   default for everyone.
7. **Rust default filter vocabulary = LOINC**.
8. **`generalizesExcludesSelf`**: a deviation from FHIR's definition, presented as a fact.
9. **`textSearch = "icd11"`**: a name with no rule in one reader that refuses the file in the
   other. Plus the hidden `TTY != SY` in `rxnorm`.
10. **`named_links` = shape `both`**: a second report column to patch a dual shape.
11. **`plainDesignationIsDisplay`, `lookupDesignationCode`, `inactiveDesignations=plain`**:
    keys that undo what the importer wrote.
12. **`displayLanguage = en-US`** contradicting `default_language = en` in five systems.
13. **Ordering spellings** (`code-length` / `target-int` / `byNumber`; `rank` → id fallback;
    `expansionOrder=stored` = three behaviours plus a parity setting plus a LOINC exception).
14. **`declaresProperties`**, the three message keys, `wholeSystem=empty`, `lookupDefinition`,
    `designationUses`, `distinctDesignationTexts` / `keepDuplicateDesignations`: plainly
    compatibility switches. Misleading only in that they look like facts.
15. **`propertyUris`**, `true_value`, `selects_members`, `aliases.literals`: duplicate or
    template forms of facts the catalog could hold directly.

---

## 11b. Redesign sketch: one way to state each idea

1. **Concepts and status.** A `concept_status` vocabulary table (`value, active, deprecated,
   listed, label`). Each concept has a status. `concept.active` is derived from it.
   "Listed" decides whole-system enumeration, walk roots, filter bases and the text-search
   candidate set, all in one place. Replaces `domain`, `conceptsWith`, `wholeActiveOnly`,
   `deprecatedStatus`, the status role's `default_value`, SUPPRESS as a marker, and the LOINC
   active mapping hidden in importers. `listing.whole = "refuse"` is the one extra fact
   (OMOP).
2. **Designations.** Items with `use`, `language`, `active`, `preferred`, and `item_use.role`
   (`fsn`, `synonym`, `display`, `definition`) plus `item_use.display_priority`. One universal
   reporting rule: stored designations with their uses, inactive ones with status inactive,
   `preferred` + no use → `preferredForLanguage`, duplicates collapse on (text, language,
   use). The display's language is `code_system.default_language`. Replaces nine keys (§3).
   `item_use.reported_as` stays (RELATEDNAMES2 is really a property).
3. **Properties and reporting.** One catalog row per stored relation, single shape. Report
   facts per row: `report` (`default`/`named`/`never`/`always`), `reported_as`,
   `also_asked_as`, `lookup_rank`, `presentation`, `uri`. No `both`, `named_links`,
   `true_value`, `propertyUris`, `lookupOrder`, `declaresProperties`. Computed values
   (`semanticTag`, `sufficientlyDefined`) are stored literals.
4. **Filters.** `behaviour.filters` (FHIR CodeSystem.filter) written by every importer. The
   catalog says how each is evaluated (`inverse_of`, `closure_from`, `union`, `filter_via`,
   `match_display`, `value_label`). Case-insensitive names and values for everyone. FHIR's
   operator definitions for everyone (`generalizes` includes self).
5. **Ordering.** `ix_order.rank` is the system order, with `order.system` describing how it
   was made. Every other order is a list of sort keys over named fields (`order.search`,
   `order.links`, `order.expansion`, `order.isaSelfFirst`).
6. **Search.** `ix.ix_word.names` (which names) plus `search` parameters (candidates,
   codeMatch, codeHits, allWordsInOneName, displayBonus, shortlist, floor, ties). TextQuery
   is the procedure.
7. **Versioning.** `version.match` (`exact`/`prefix`/`semver`) plus `version.pattern`. FHIR's
   `versionAlgorithm` output lives in `code_system.resource`.
8. **Identity and naming.** `code_system.title` (and `titles`) reported by `$lookup`; `name`
   FHIR-valid; `code_pattern`; `compositional` as the one "may be expressions / never closed"
   fact.
9. **Implicit resources.** `implicitValueSets` and `implicitMaps` as URL templates with
   compose templates and display texts.
10. **Identifier schemes.** On the identifier property row: `resolves` semantics,
    `reported_as` (ICD-11 classificationCode), `extension_url`. NDC 11-digit forms as
    concepts.

## 11c. What must stay procedural, and how the file names it

| procedure | file names it as | the data around it |
|---|---|---|
| SNOMED CT compositional grammar, ECL, normal forms, MRCM | `grammar = "snomed"` | refset metadata (language tag, association relationship, history profile), roots, code pattern, filter list |
| ICD-11 postcoordination validation | `grammar = "icd11"` | axis and root records (already data) |
| CPT modifier parsing | `grammar = "cpt"` | filters list |
| Value grammars of filters (`CUI:`/`AUI:`, `LL` vs term, `mapped:`) | part of the grammar, or a `filterValueGrammar` name | filters list |
| SNOMED CT display / language-refset ranking (dialects, acceptability) | `displayContexts` + record role `language` | already data; the table of tags moves into the relation rows |
| Name and code scoring (`TextQuery.nameRank`, `codeRank`) | `ix.ix_word.format = text-match/1` | search parameters |
| Stemming | `ix.ix_word.stemmers` names | none |
| Implicit VS/CM URL template matching | built-in, generic | templates in the file |
| Version pattern parsing (MMDDYYYY, edition URI) | `version.pattern` names a pattern language | patterns |
| SNOMED CT walk and LOINC hierarchy order computation | importer only | stored arrays (`derived-by-importer`) |

Everything else in the current key list is either a fact that the restructured shapes above
state directly, or a compatibility switch to delete in favour of one behaviour for every
system.

---

## What I verified and what I inferred

- Verified by reading code: every JS and Rust file:line cited, the meaning of each key in both
  readers, the SY/TTY/STATUS/DEPRECATED literals, the unused Rust fields (`deprecated_status`,
  `declares_properties`, `unknown_code_version`, `TextSearch::Icd11`), the LOINC default
  vocabulary in Rust, the preferredForLanguage side effect, and the versionAlgorithm prefix
  match.
- Verified by querying files (read-only): RxNorm SUPPRESS/status/active counts, LOINC STATUS
  vs active, UNII plain-display items and zero preferred, preferred/use distributions,
  `named_links` = `both`, `compositional`, `default_language`, `name`/`title`.
- Counted by grep: about 115 Rust and about 10 JS system-comparison sites. These are counts of
  lines, not of distinct rules. I classified the ones listed in §9.2 and not every hit.
- Inferred, not run: that a parameterised search reproduces all four rankings (§7.1); the
  answer changes each "delete / universal" recommendation causes (I did not run either
  server); the Rust presentation link-part paths (from spec2 R3-12 and the README).
