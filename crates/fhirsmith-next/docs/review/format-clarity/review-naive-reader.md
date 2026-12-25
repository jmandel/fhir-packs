# tx-terminology/1: naive-reader review of keys and catalog columns

Scope: the 9 dumps in `task206/dumps/` (meta keys, `property`, `item_use`; the `code_system` query failed in every dump with `no such column: url`, so code_system rows were not reviewed as data, only through schema.sql later).

Order of work, stated honestly: section 1 was written from the dumps alone, before I opened README.md, schema.sql or any code. Sections 2 and later come after reading the doc and then the code.

Confidence: **sure** = I would bet on it; **guess** = plausible reading; **no idea** = name and value do not tell me.

---

## 1. Guesses from the dumps alone (written before reading docs or code)

### 1.1 Top-level meta keys

| key (example) | my guess | conf |
|---|---|---|
| `format = tx-terminology/1` | file format id and version | sure |
| `requires = ["identifier-text"]` | reader features a reader must support to open the file; "identifier-text" maybe means identifiers are stored as text | guess (what identifier-text is: no idea) |
| `languages = ["en-US"]` / LOINC list of 22 | languages that have designations in the file | sure |
| `titles = {"en": ...}` (ICD-11) | CodeSystem.title per language | sure |
| `searchTieBreak = code / rank / code-length / display` | when text search scores tie, sort by this | guess. `rank` = rank of what? `code-length` = shorter code first (SNOMED)? |
| `linkOrder = property-seq / seq / target-int` | order in which link (relationship) values are returned for a concept. `seq` = stored order, `property-seq` = by property then stored order, `target-int` = sort targets as integers (OMOP) | guess |
| `derived-by-importer = [{"table":"ix_order","name":"walk"}, ...]` | lists derived index tables the importer already built so the reader need not rebuild them | guess |
| `ix.ix_word.format = text-match/1` | version of the word index format | sure |
| `ix.ix_word.names = {"items":{"designations":true,"conceptsWith":"SUPPRESS","language":"en"}}` | what text goes into the word index. `designations` = index all designations. `conceptsWith:"SUPPRESS"` = **no idea** (only concepts that have SUPPRESS? or exclude them?). `includeUses`/`excludeUses` = which designation uses to index; `null` in includeUses = designations with no use. `active:true` (SNOMED) = only active designations. `display:"en"` (LOINC) = index the display in en. `counts:true` = store counts of something | guess; conceptsWith no idea |
| `ix.ix_word.stemmers = {"en":"natural:PorterStemmer"}` | stemmer per language, named after JS library `natural`/snowball | sure (and it names a JS library, which is reader-specific) |
| `ix.ix_order.walk.reached = 371737` | number of concepts reached by a hierarchy walk building ix_order | guess |
| `ix.ix_key.normalForm.stats` | stats of building SNOMED normal-form key index | sure |
| `propertyUris = [["code","http://id.who.int/icd/schema/entityId"], ...]` (ICD-11) | URIs for properties — but the property table already has a uri column, so why here? Maybe for the CodeSystem resource's property declaration list. Duplicate data | guess |
| `displayContexts = {"relations":[...509007],"preferred":"...548007","use":{...013009}}` (SNOMED) | how to pick display: language refset 509007 (US English), preferred acceptability 548007, use Synonym | guess |
| `edition = 900000000000207008` | SNOMED edition module id | sure |
| `moduleDependencies = [[module, dependsOn, srcTime, tgtTime], ...]` | SNOMED module dependency refset rows | sure |

### 1.2 behaviour.* keys

| key = example (system) | my guess | conf |
|---|---|---|
| `declaresProperties = false` (RxNorm, SNOMED, LOINC) | the CodeSystem resource does not list its properties? or the reader should not declare properties in $lookup? | no idea (negative name; what is suppressed?) |
| `deprecatedStatus = ["archived"]` (RxNorm) | concept status values that count as deprecated | guess |
| `designationUses = "drop"` (RxNorm) | drop the `use` of designations when reporting them (RxNorm TTY as use?) | guess |
| `displayDesignation = "first" / "none" / "distinct"` | whether the display is also returned as a designation: first = ?, none = never, distinct = only if different | guess, low |
| `displayLanguage = "en-US"` (all 9) | language of the display text | sure. Same value on every system, so why a key? |
| `distinctDesignationTexts = true` (RxNorm) | de-duplicate designations with same text | guess |
| `domain = "SUPPRESS"` (RxNorm) | (owner already flagged) I'd guess "suppress something in the domain" | no idea |
| `expansionOrder = "stored" / "stored-self-first"` | order expansion results in stored order; self-first = for is-a filters, put the root concept first | guess |
| `inactiveDesignations = "plain" / "status"` | how inactive designations are returned: plain = like any other, status = flagged with a status extension | guess |
| `lookupOrder = {"ranks":{...},"other":N,"concept":8,"byCode":true}` | order of properties in $lookup output. `concept` = ? `byCode` = sort ties by code? Note NDC, UNII, CPT, ICD-11 all carry LOINC ranks (CLASS, COMPONENT, ...) that do not exist in those systems | guess; values look copied |
| `textSearch = "rxnorm" / "snomed" / "loinc" / "icd11"` | named per-system text-search algorithm in the reader | sure it is a named algorithm; what it does: no idea |
| `versionAlgorithm = "date" / "url" / "natural"` | how versions compare; `url` = SNOMED version is a URL | guess |
| `versionFormat = "MMDDYYYY"` (RxNorm) | version string format to parse as a date | sure |
| `aliases = {"extension":"...classificationCode"}` / `{"parameter":"classificationCode",...}` / NDC `{"literals":{"code-type":"11-digit","synonym":"{code}"}}` | alternative ways to address a code: e.g. accept the classification code via a parameter or extension; NDC literals = ??? | no idea for NDC; guess for ICD |
| `filters = [{"code":..,"operator":[..],"values":[..],"property":..,"where":{..}}]` | filters advertised in CodeSystem.filter, and for OMOP a filter `domain` that maps to property `domain-id` restricted to standard concepts | guess |
| `keepDuplicateDesignations = true` (ICD-11) | opposite of distinctDesignationTexts? | guess; why two keys? |
| `lookupName = "title"` | $lookup `name` output parameter = CodeSystem title (vs name) | guess |
| `preferredForLanguage = true` | mark designation as preferred for its language? | no idea |
| `grammar = "icd11" / "snomed" / "cpt"` | named post-coordination/expression grammar | sure it is named; what each does: depends on reader |
| `filterCheckMessage` / `filterLocateMessage` / `locateMessage` | message templates for errors, needed to match a reference server text | guess (when each is used: no idea) |
| `implicitMaps = {"base":..,"maps":[[system, id]],"used":"to-"}` | implicit ConceptMaps at base+id; `used:"to-"` = no idea | guess / no idea for used |
| `implicitValueSets = "omop" / "snomed" / "loinc"` | named algorithm for implicit value set URLs (e.g. `?fhir_vs=isa/...`) | sure it is named; patterns: no idea |
| `wholeSystem = "refuse" / "empty"` (OMOP / UNII) | what to do when asked to expand all of the system: refuse = error; empty = return nothing? | guess |
| `plainDesignationIsDisplay = true` (UNII) | a designation with no use is the display | guess |
| `expansionLimit = 1000` (CPT) | max expansion size | sure (why per-system?) |
| `lookupCopyright = true` (CPT) | return copyright in $lookup | sure |
| `lookupDesignationCode = "designationType"` (CPT) | property `designationType` provides the designation use code | guess |
| `displayRegex = "designations"` (SNOMED) | regex filter on display matches against all designations | guess |
| `generalizesExcludesSelf = true` (SNOMED) | `generalizes` filter does not include the concept itself | guess |
| `lookupDefinition = false` (SNOMED) | do not return `definition` in $lookup | guess |
| `wholeActiveOnly = true` (SNOMED) | expanding the whole system returns only active concepts | guess |

### 1.3 `property` columns

| column (values seen) | my guess | conf |
|---|---|---|
| `id`, `cs_id`, `code` | row id, code-system id, property code | sure |
| `uri` | CodeSystem.property.uri. LOINC row 45 has uri `answers-for` (not a URI) | sure, but row 45 is odd |
| `display` | property description/label | sure |
| `concept_id` | property is itself a concept in the system (SNOMED attributes)? always empty in dumps | guess |
| `shape = literal / link / union / record / identifier` | storage kind: literal value, link to another concept, union of other properties, record = structured multi-field row, identifier = alternate code | guess (union of what is not shown in the row) |
| `role = status` (LOINC STATUS only) | the property carries the concept status | guess |
| `fhir_type = code/string/boolean/Coding/dateTime/date` | CodeSystem.property.type | sure |
| `subject_kind = concept / item / blank` | what the property is attached to: concept, or designation item (CPT designationType). Blank on some ICD-11 rows | guess; blank = no idea |
| `subsumption = 1` (parent rows) | this link is the is-a hierarchy | sure |
| `closure_from = 47` (LOINC parent) | the transitive closure for this property is precomputed in property 47 (ancestor) | guess |
| `filterable` | usable in ValueSet filters | sure |
| `refinable` (SNOMED attributes, SNOMED is-a) | usable in expression refinements | guess |
| `wildcard` (RxNorm links, SNOMED attrs) | filter value may be `*`? | no idea |
| `inverse_of` (ICD child=1, LOINC child=1? AnswerList=45) | this property is the inverse of property id N, so values come from reverse lookup | guess. AnswerList inverse_of 45 (a union) is odd |
| `by_target` | index by target concept exists / filter "has link to X" supported | guess |
| `by_subject` | identifier lookup by subject | no idea |
| `ordered` (LOINC Answer) | values have an order | guess |
| `filter_ops = ["=","in"]` | allowed filter operators; empty on most rows even when filterable=1 (what default?) | guess |
| `report = never / named / always` | whether $lookup reports it: never; named = only when asked by name; always | guess |
| `fields` (ICD-11 record) | column schema for record shape | sure |
| `reported_as = parent / sufficientlyDefined` | name used in output instead of `code` | sure |
| `also_asked_as = ["module"] / ["answer-list"]` | alias names accepted in requests (filters/lookup property param) | guess |
| `true_value = 900000000000073002` (SNOMED definitionStatusId) | when reported as boolean, this value means true | guess |
| `named_links` | ? | no idea |
| `name_any_case` (RxNorm TTY/SAB/STY) | property name matched case-insensitively | guess |
| `value_any_case` | filter value matched case-insensitively | guess |
| `default_value = NotStated` (LOINC STATUS) | value assumed when the concept has none | guess |
| `match_display` (all LOINC links) | filter value may be matched against target display not just code | guess |
| `selects_members` (LOINC answers-for) | filter on this property selects members of a list (answer list) | no idea |
| `value_system` | code system of the values (for Coding values) | guess |
| `presentation = {"parts":["description","code-display"]} / {"value":"coding"} / {"value":"display","parts":["partCode"]}` | how to render in $lookup: value as coding/display/string; parts = sub-parameters | guess |

### 1.4 `item_use` columns

| column | my guess | conf |
|---|---|---|
| `use_id`, `system`, `code`, `display` | designation.use Coding | sure |
| `reported_as` (LOINC RELATEDNAMES2 = RELATEDNAMES2) | output name for this use, but it equals code, so what is it for? | no idea |
| `role = synonym / fsn / name` | semantic role in the reader: fsn = fully specified name; synonym; name = display candidate? | guess |

### 1.5 Notable values that look like proxies or copies (first impression)

- RxNorm `behaviour.domain = "SUPPRESS"` and `ix.ix_word.names.items.conceptsWith = "SUPPRESS"`: same property code used as a selector in two places; I can't tell what either does.
- `lookupOrder` in NDC, UNII, CPT, ICD-11 is the LOINC rank table verbatim (CLASS, COMPONENT, ..., RELATEDNAMES2) — those property codes don't exist in those files.
- ICD-11 `propertyUris` lists two property codes with the same URI `http://id.who.int/icd/schema/code` (`classificationCode` and `shortCode` in the catalog).
- LOINC union row 45: `code = Answer`, `uri = answers-for` — a union's member list seems stuffed into `uri`.
- SNOMED's is-a property has `code = 116680003` and `reported_as = parent`; LOINC/ICD-11 call it `parent` directly. Same idea, two shapes.
- NDC catalog: every `uri` empty, every fhir_type `string` (even dates, booleans like `sample`, `is_original_packager`), a property named `active` of type string, while `behaviour.filters` advertises `inactive` which has no property row.
- `distinctDesignationTexts` (RxNorm) vs `keepDuplicateDesignations` (ICD-11): looks like one idea with two names and opposite polarity.
- `filterCheckMessage` / `filterLocateMessage` / `locateMessage`: error text stored as data with no indication of which operation emits it.
- `displayLanguage = "en-US"` on all 9, including ICD-11 which has `languages = ["en","es","fr"]` and LOINC whose display is en-US.
- Three named algorithms (`textSearch`, `grammar`, `implicitValueSets`) plus `versionAlgorithm`, i.e. per-system rules living in readers under a name.

---

## 2. Guesses checked against README.md and schema.sql

Sources: `task204/js/tx/sqlite-v2/README.md` (cited as README:line) and `task204/js/tx/importers/sqlite-v2/schema.sql` (schema:line).

One correction to section 1 first. I misread LOINC property row 45 as "a union's member list stuffed into `uri`". It is a property whose **code** is `Answer|answers-for`. That code contains the dump's column separator, so the row looked shifted. The real finding is that a storage helper has a code containing `|`; see finding A9. The `code_system` dump failed because the column is `uri` (schema:26), not `url` as FHIR names it.

Verdict: **right** = the doc confirms my guess; **partly** = the gist was right but I missed a rule that matters; **wrong** / **no idea** = fails the instant-understanding test.

### 2.1 behaviour.* keys

| key | verdict | what the doc says it is |
|---|---|---|
| `domain` | no idea | the concepts that answers select are those with any row of this property (README:202) |
| `declaresProperties` | no idea | whether expansions carry property definitions (README:222) |
| `deprecatedStatus` | right | status values that mean deprecated; it only works if the catalog has a `role='status'` row |
| `designationUses` | right | `drop` means no designation reports a use |
| `displayDesignation` | **wrong** | `distinct` means *keep every designation, equal texts included*. That is the opposite of what the word says (README:217) |
| `distinctDesignationTexts` | right | dedupe stored designations by text |
| `keepDuplicateDesignations` | partly | expansion rows only. The default is to dedupe in expansions, which is the opposite default to `distinctDesignationTexts`. JS refuses `true` |
| `inactiveDesignations` | right | `plain` = listed like active designations |
| `plainDesignationIsDisplay` | right | "plain" here means "no use", while `inactiveDesignations` uses `plain` to mean "like active" |
| `preferredForLanguage` | no idea | report a preferred item that has no use with the use `hl7TermMaintInfra#preferredForLanguage` |
| `displayLanguage` | right | but the same `en-US` value appears in all 9 files |
| `expansionOrder` | right | |
| `lookupOrder` | partly | `concept` means *code-valued property*, not concept |
| `textSearch` | named only | the doc spells out the rules hidden behind each name (README:200) |
| `versionAlgorithm` | partly | `url` / `date` / `natural` all match by prefix; only `semver` and `integer` differ; `url` also turns on partial-version resolution |
| `versionFormat` | right | used only to describe the version in text |
| `aliases` | no idea (NDC), partly (ICD) | three unrelated sub-keys: an output parameter name, a Coding extension URL, and literal overrides when a concept is read through an identifier |
| `filters` | partly | a whitelist; it also defines new filters (`property`, `where`) and reserves the code `inactive` |
| `lookupName` | right | |
| `grammar` | named only | |
| `locateMessage` / `filterLocateMessage` / `filterCheckMessage` | partly | which operation emits which message only comes from the doc |
| `implicitMaps` | partly; `used` no idea | `used` is a URL infix that also switches on "offer the map whether or not it translates" |
| `implicitValueSets` | named only | |
| `wholeSystem` | right | `empty` / `refuse` |
| `wholeActiveOnly` | right | a second key about the same whole-system include |
| `expansionLimit`, `lookupCopyright`, `lookupDefinition`, `generalizesExcludesSelf`, `displayRegex` | right | |
| `lookupDesignationCode` | partly | lists each item that has this item-literal again as a `designation` with a `code` part |

### 2.2 Top-level meta keys

| key | verdict | doc |
|---|---|---|
| `propertyUris` | **wrong** | not a URI table: it is "the only properties an expansion of all properties lists, in that order" (README:174) |
| `linkOrder` | right | the JS LOINC and RxNorm adapters ignore it (README:242-244) |
| `searchTieBreak` | partly | `rank` means *stored order*, the same thing `expansionOrder` calls `stored` |
| `ix.ix_word.names.conceptsWith` | no idea | only items of concepts that have a row of this property. RxNorm repeats `behaviour.domain` here |
| `displayContexts` | right | SNOMED language refsets, preferred acceptability, and synonym use |
| `requires`, `derived-by-importer`, `ix.*`, `edition`, `moduleDependencies`, `titles`, `languages`, `format` | right | |

### 2.3 Catalog columns

| column | verdict | doc |
|---|---|---|
| `wildcard` | no idea | included in ECL `* : * = x` (schema:84). Nothing says ECL |
| `by_subject` | no idea | storage index flag (schema:87) |
| `named_links` | no idea | links are read only where the property is named (schema:90) |
| `selects_members` | no idea | `=`/`in` select the members of the lists it links to (schema:104) |
| `filter_ops` | partly | **NULL means "the server's rule for the system"** (schema:93-94) |
| `report` | right | |
| `item_use.reported_as` | no idea | items of this use become *property values* rather than designations (schema:65). Same column name as `property.reported_as`, which only renames |
| `item_use.role` | partly | `name` means "accepted as a display"; `fsn` and `synonym` come from SNOMED |
| `shape` | right | `union` is shown only through `property_member` |
| `closure_from`, `inverse_of`, `subsumption`, `refinable`, `ordered`, `true_value`, `also_asked_as`, `default_value`, `match_display`, `name_any_case`, `value_any_case`, `value_system`, `presentation`, `fields`, `subject_kind`, `concept_id` | right (`refinable`, `closure_from`: guess confirmed) | |

---

## 3. Doc vs code: what the readers actually do

Below, "JS" means `task204/js/tx/sqlite-v2/` (verified by reading the code). "Rust" means `~/hobby/fhirsmith-next/src` (spot-checked: format1.rs, edition.rs, facts.rs, filters.rs) and `crates/tx-import/src/importers` (the importers that wrote the NDC, UNII, CPT, ICD-11 and OMOP files).

### Format-wide: the readers still choose rules by system URI

- JS `dialects.js:175-180` `dialectFor(system)` picks `loinc` / `rxnorm` / `snomed` filter rules by URI. These include hard-coded LOINC relationship, property and status lists (`dialects.js:26-40`), the `LIST`, `answers-for`, `ancestor` and `copyright` filters, and RxNorm's `CUI:` / `AUI:` value grammar.
- Rust `edition.rs:1381-1396` does the same: `self.system == LOINC` / `== RXN` with names hard-coded, plus `filters.rs:405` (`TTY|STY|SAB`) and `typed_bulk.rs:335,356`.
- Consequence: several catalog columns are written but are not what drives the answer. The JS LOINC dialect selects answer-list members itself, ignoring `selects_members`. JS matches every literal without case, ignoring `value_any_case` (README:306). The JS LOINC and RxNorm adapters ignore `linkOrder`. These are the "effect depends on the reader" cases below.

### A. Misleading: the name suggests something else, or the mechanism is hidden

**A1. `behaviour.domain = "SUPPRESS"` (RxNorm). Same idea also appears as `ix.ix_word.names.items.conceptsWith = "SUPPRESS"` and as `status` derived from SUPPRESS.**
- A newcomer would think: something about suppression, or a "domain" in the OMOP sense. OMOP's file has a *filter* called `domain`, so the same word means two unrelated things in two files.
- What it does: every expansion, filter, whole-system include, count and text-search base set is ANDed with "has any SUPPRESS literal, active or not". JS: `compile.js:146-150` (`domain()`), applied at `compile.js:124` (whole system) and `:140` (filters); `store.js:541-545`; `text-index.js:631-643`; the count path at `provider.js:1362`. Rust: `edition.rs:1398-1418`.
- Behaviour the doc does not state: an include that **enumerates** codes is *not* restricted (`compile.js:129-135` pushes the ids without `domain()`). So an archived RXCUI listed by code is still selected. README:202 says "no expansion ... selects them".
- Why the gap exists: the importer writes a SUPPRESS literal for every concept seen in RXNCONSO. "Has SUPPRESS" therefore happens to equal "in the current release, not RXNATOMARCHIVE-only" (`rxnorm.rs:1115-1117`). The same presence test also derives the `status` literal (`obsolete` vs `archived`, `rxnorm.rs:1087-1094`).
- Replacement: say it with the status the file already stores. One key, same shape as `deprecatedStatus`:
  `behaviour.statusMeaning = {"archived": {"deprecated": true, "selectable": false}}`
  - RxNorm writes that. No other system writes it.
  - "selectable: false" = kept for `$lookup` / validate-code, never selected by expansion, filter, count or text search.
  - Delete `domain`, `deprecatedStatus` and `conceptsWith`. The word index takes the same rule: it never holds unselectable concepts.
  - If a status-free marker is preferred, put the fact in the id layout instead (concepts 1..A active, A+1..L inactive but listed, L+1..N history-only) with `code_system.listed_count`. That is the same mechanism `active_count` already uses.
- Note: the dumped RxNorm file has **no** `role='status'` catalog row (rows 1-60 contiguous, no `status`). Its `deprecatedStatus = ["archived"]` is therefore inert: JS `provider.js:504-506` returns false when `statusProp` is missing. Both importers now write the row (`import-rxnorm-v2.module.js:103`, `rxnorm.rs:1052`), so this file is stale. Nothing refuses it.

**A2. `behaviour.textSearch = "rxnorm"` (and `snomed`, `loinc`, `icd11`)**
- A newcomer would think: "use the RxNorm search", with no idea what that means.
- What it does (JS `text-index.js:71-75`, `:631-643`; Rust `edition.rs:1421-1440`):
  - candidates = domain ∩ concepts with a `TTY` literal other than `'SY'`; the property code `TTY` and value `SY` are hard-coded in both readers;
  - several words must occur in one name;
  - ties by code.
  - `snomed`: designations in the request language, shortlist by word count, identifier digits first, active only.
  - `loinc`: code-range matching.
- Why: each name freezes one upstream provider's ranking. Two of the rules are plain RxNorm facts (which term types are searchable; the domain) living in code.
- Replacement: one generic search with parameters, all data:
  - RxNorm `{"rank": "best-name", "multiWord": "one-name", "conceptsWith": {"TTY": {"notIn": ["SY"]}}}`
  - SNOMED `{"rank": "best-name", "shortlistByWordCount": true, "activeOnly": true, "codeDigitsFirst": true}`
  - LOINC `{"rank": "best-name", "codeRanges": true}`
  - Where a ranking really is procedural, keep the name, but move the TTY/SY rule out of it.

**A3. `behaviour.displayDesignation = "distinct"` (LOINC) / `"first"` (RxNorm, the default) / `"none"` (SNOMED)**
- A newcomer would think: `distinct` = list the display only if it differs from the designations.
- What it does: `distinct` keeps every designation including equal texts. `first` drops the first designation whose text equals the display (JS `provider.js:553-560`).
- Reader-dependent: Rust's `first` drops the first equal designation **whose use is not `SY`** (`facts.rs:1828-1833`, "not a synonym: cs-rxnorm.js"). The JS reader has no SY exception. That is an RxNorm rule inside a generic value, and the readers disagree.
- Related: `plainDesignationIsDisplay` (UNII) is a second rule for the same idea (drop designations that repeat the display).
- Replacement: one key that names the action:
  `behaviour.designationRepeatingDisplay = {"listDisplay": bool, "drop": [...]}`, with `drop` drawn from `"first"`, `"untyped"`, `{"exceptUses": [...]}`.
  - SNOMED `{"listDisplay": false}`
  - LOINC `{"listDisplay": true, "drop": []}`
  - RxNorm `{"listDisplay": true, "drop": [{"first": true, "exceptUses": ["SY"]}]}` (if the Rust behaviour is the correct one)
  - UNII `{"listDisplay": true, "drop": ["first", "untyped"]}`
  - Delete `plainDesignationIsDisplay`.

**A4. `distinctDesignationTexts = true` (RxNorm) and `keepDuplicateDesignations = true` (ICD-11)**
- A newcomer would think: one idea with two names and opposite polarity. That is exactly what it is.
- What they do:
  - `distinctDesignationTexts` dedupes at read time, so everywhere (`store.js:834-843`).
  - `keepDuplicateDesignations` concerns expansion rows only, whose *default* is to dedupe. JS refuses `true` (`store.js:349-351`).
  - So by default `$lookup` keeps duplicates and expansions drop them. The default differs by operation and no key says so.
- Replacement: `behaviour.duplicateDesignationTexts = {"lookup": "keep"|"drop", "expansion": "keep"|"drop"}`
  - default `{"lookup": "keep", "expansion": "drop"}`
  - RxNorm `{"lookup": "drop", "expansion": "drop"}`
  - ICD-11 `{"lookup": "keep", "expansion": "keep"}`
  - Delete both old keys.

**A5. `behaviour.lookupOrder` in NDC, UNII, CPT and ICD-11 = the LOINC rank table**
- A newcomer would think: these systems have CLASS / COMPONENT / TIME_ASPCT properties. They do not.
- What it does: ranks by reported name. A name not listed goes to `concept` (8) if its value is a `valueCode`, else `other` (10) (JS `provider.js:1420-1437`). So in these files the only active parts are `parent`/`child` = 9 and code-valued = 8, other = 10. For ICD-11 that means code-valued properties first, then parent/child, then the rest. For NDC, UNII and CPT (no parent/child, no code-valued concept properties in the catalog) it is probably a no-op (inferred, not run).
- Why: the importers say "the order the reader applied before the key" (`ndc.rs:650`, `unii.rs:213`, `icd11.rs:954`, `cpt.rs:345`). A former reader default, which was LOINC's, was frozen into every file.
- `concept` is misnamed: it means *code-valued*.
- Replacement:
  - rename `concept` to `codeValued`;
  - each importer writes only names its system has:
    - ICD-11 `{"ranks": {"parent": 9, "child": 9}, "codeValued": 8, "other": 10}`, or better, the real order as a list: `{"order": [{"valueType": "code"}, "parent", "child", "*"]}`;
    - NDC, UNII and CPT write nothing, after a `$lookup` diff confirms no change.

**A6. `propertyUris` (ICD-11, top-level)**
- A newcomer would think: a URI table, which duplicates `property.uri`.
- What it does: "the only properties an expansion of all properties lists, in that order" (README:174). Rust `format1.rs:1635-1651`, `expand.rs:4085`. JS only checks it.
- Data issue: it gives `classificationCode` the URI `.../schema/code`, which the catalog also gives to `shortCode` (rows 4 and 11). Two catalog rows (a literal and an identifier) carry one fact (the short code).
- Replacement: `behaviour.expansionAllProperties = ["code", "classKind", "classificationCode", "notSelectable"]` (codes only; URIs from the catalog), or a catalog column `expansion_rank`. Merge the duplicate short-code rows, or mark one as the reporting view of the other.

**A7. `behaviour.aliases` (ICD-11: `{"parameter", "extension"}`; NDC: `{"literals": {"code-type": "11-digit", "synonym": "{code}"}}`)**
- A newcomer would think: alternative codes. For NDC that is wrong: 11-digit forms have `identifier.resolves = 2`, "a code in its own right" (schema:140-143), not an alias.
- What it does: three unrelated facts about an identifier scheme:
  - an output parameter name for validate-code;
  - a Coding extension that restates the alias;
  - property values to report when a concept is reached through the identifier (`{code}` is a template).
  - JS refuses any file that sets it (`store.js:352`).
- Replacement: put the facts on the identifier scheme's own catalog row, where the scheme is defined:
  - `property.code_parameter = "classificationCode"` and `property.code_extension = "http://id.who.int/icd/schema/extension/classificationCode"` on ICD-11 `shortCode`;
  - `property.reports_when_used = {"code-type": "11-digit", "synonym": "{code}"}` on NDC `code11`;
  - delete `behaviour.aliases`.

**A8. `behaviour.versionAlgorithm = "date"` (RxNorm, NDC, UNII, OMOP, CPT, ICD-11), `"natural"` (LOINC), `"url"` (SNOMED)**
- A newcomer would think: FHIR `CodeSystem.versionAlgorithm`, so date-ordered vs natural-ordered matching.
- What it does: matching uses `versionMatchesByAlgorithm` (`library/fhir/version-utilities.js:910-928`): `semver` uses semver, `integer` never matches, **everything else is prefix match**. So `date` and `natural` behave identically. `url` is not a FHIR code; it switches on partial-version resolution (JS `provider.js:1615-1618`, Rust `catalog.rs:1005,1580`).
- Replacement: say the mechanism.
  - `behaviour.versionMatch = "prefix"` for all except semver systems;
  - SNOMED adds `behaviour.partialVersion = {"before": "/version/"}`;
  - keep `versionAlgorithm` only as the FHIR value reported to clients (if it is reported), with FHIR codes only.

**A9. Storage codes in the property namespace: `Answer|answers-for` (LOINC union), `has_precise_ingredient@RN` (RxNorm), `AUI:<REL>` (RxNorm)**
- A newcomer would think: `|` reads as FHIR's `url|version` separator, and it broke the dump. `@RN` reads as a real RxNorm property.
- What they are: build-time helpers (a union target for `AnswerList.inverse_of`; RELA split by REL).
- Hidden rule: JS `provider.js:1467` excludes any code containing `@` from property definitions, even though `report = 'never'` already says so.
- Replacement:
  - one explicit column, `property.internal = 1` (or rely on `report = 'never'` and delete the `@` test);
  - give helpers plain names (`answer-lists` for the union);
  - forbid `|` in property codes.

**A10. `property.filter_ops` NULL and `behaviour.filters`: one idea in two places, with a per-system default**
- A newcomer would think: NULL = no operators, or all operators.
- What it does: NULL = "the server's rule for the system" (schema:93-94). In JS RxNorm NULL means `=`/`in` (`dialects.js:46-48`). Rust: `filters.rs:405-414`.
- Meanwhile `behaviour.filters` repeats the whitelist (NDC lists `category`, `kind`, `code-type`, which the catalog also marks `filterable = 1` with NULL ops). It also *defines* filters (`property`, `where`: OMOP `domain` reads `domain-id` where `standard-concept = S`) and reserves `inactive`.
- Replacement: one place. Every filterable catalog row carries explicit `filter_ops` and optional `filter_values`; NULL is not allowed when `filterable = 1`.
  - Filters that are not a property get their own catalog row of shape `filter` with `reads` and `where`:
    - OMOP `domain`: `{"reads": "domain-id", "where": {"standard-concept": "S"}}`;
    - NDC `inactive`: FHIR's concept status, named as such.
  - `behaviour.filters` is then the FHIR `CodeSystem.filter` list derived from the catalog, or is deleted.

**A11. `behaviour.implicitMaps.used = "to-"` (OMOP)**
- What it does: the URL infix of the "used" map, *and* "offer the map whether or not it translates the code". JS refuses it (`store.js:353-356`).
- Replacement: `{"usedUrl": "{base}to-{key}", "offerAlways": true}`, two facts with two names.

**A12. `property.wildcard = 1` on RxNorm links**
- Name: says nothing about ECL. Effect: only ECL `*` attribute matching (JS `compile.js:855-862`). RxNorm has no grammar, so the 1s are dead data (`rxnorm.rs:804`).
- Replacement: merge `refinable` and `wildcard` into `ecl_attribute TEXT` (`NULL` | `named` | `named+wildcard`). RxNorm writes NULL.

**A13. `item_use.reported_as = "RELATEDNAMES2"` (LOINC)**
- Same column name as `property.reported_as` ("rename"), but here it changes the *kind*: these items stop being designations and become property values (schema:65-66).
- Replacement: `item_use.as_property = "RELATEDNAMES2"`.

### B. Opaque: cannot be understood without the doc

| key / value | why opaque | fix |
|---|---|---|
| `behaviour.declaresProperties = false` (SNOMED, LOINC, RxNorm) | reads like "the file declares no properties". It means "expansions omit property definitions". The reader also always adds `parent`, `child` and `inactive` and drops `@` codes (`provider.js:1460-1469`) | `expansionDeclaresProperties` (positive), or name the FHIR element: `expansion.property` |
| `behaviour.preferredForLanguage = true` (ICD-11, NDC, UNII, CPT, OMOP) | named after the use code it *emits* | delete: the importer writes that use on the items (an `item_use` row with `system = hl7TermMaintInfra`) |
| `behaviour.designationUses = "drop"` (RxNorm) | "drop" could mean drop designations | `reportDesignationUse = false`, or a column `item_use.reported = 0` on the TTY uses |
| `behaviour.displayLanguage = "en-US"` (all 9) | duplicates `code_system.default_language`; ICD-11 has `languages = ["en","es","fr"]` | delete, using `default_language`; write it only where display language ≠ default language (inferred: code_system rows not dumped) |
| `behaviour.wholeSystem` + `wholeActiveOnly` | two keys for one question | `wholeSystemInclude = "all" \| "active" \| "none" \| "refuse"`: SNOMED `active`, UNII `none`, OMOP `refuse` |
| `locateMessage`, `filterLocateMessage`, `filterCheckMessage` | which operation emits which; LOINC and OMOP put different texts under the same names | `behaviour.messages = {"unknownCode": ..., "filterUnknownCode": ..., "filterNotSelected": ...}` |
| `searchTieBreak = "rank"` vs `expansionOrder = "stored"` | one stored order, two words; both keys sit outside `behaviour.*` with `linkOrder` | value `stored`; move `linkOrder` and `searchTieBreak` under `behaviour.` |
| `linkOrder` | the JS LOINC and RxNorm adapters ignore it (README:242-244) | make both readers obey it, or state that it applies only to adapter-free systems |
| `lookupDesignationCode = "designationType"` (CPT) | why not `item.use_id`? It re-lists designations with a non-FHIR `code` part | rename `lookupDesignationExtraCode`, or store the type as the item use |
| `implicitValueSets`, `grammar` | named algorithms | `implicitValueSets` could be data: `[{"url": "http://loinc.org/vs/{code}", "codePrefix": "LP", "filter": {"property": "ancestor", "op": "=", "value": "{code}"}}, ...]`; `grammar` is procedural, so keeping the name is fine |
| `property.named_links`, `by_target`, `by_subject` | storage and read-path flags | fine as storage; `named_links` → `links_only_when_named` |
| `property.selects_members` (LOINC answers-for) | JS ignores it (the dialect does the work); Rust obeys it (`edition.rs:1225`) | `filter_selects = "list-members"`, and have the JS dialect read it |
| `property.value_any_case` | JS ignores it (README:306); Rust obeys it (`edition.rs:1302`, `filters.rs:1314`). The readers answer differently for a file that sets 0 | make JS obey it |
| `item_use.role` | `fsn`/`synonym` are SNOMED words and `name` is LOINC's, all for "acceptable as display". ICD-11's `fullySpecifiedName` use has **no** role (same idea, said differently) | `role = "fsn" \| "display-acceptable"`; ICD-11 writes `fsn` on `fullySpecifiedName` |
| `displayContexts = {relations, preferred, use}` | SNOMED terms behind generic names | `displayRanking = {"languageRefsets": [...], "preferredAcceptability": "...", "use": {...}}` |
| `ix.ix_word.stemmers = "natural:PorterStemmer"` | names a JS npm class; Rust must emulate it | acceptable as an implementation id; document the algorithm (Porter 1980) next to it |
| `presentation.parts = ["partCode"]` | a LOINC word | fine; document |
| `requires = ["identifier-text"]` | feature name | fine |
| Rust-only `behaviour.unknownCodeVersion` | in Rust `KNOWN_KEYS` (`file_facts.rs:70`, `format1.rs:361`), absent from README and JS | document it, or drop it |
| NDC catalog: every `uri` empty; `fhir_type = string` for dates and booleans; a literal `active` ("true"/"false") duplicating `concept.active`; `inactive` advertised as a filter | the data does not say what the fields are | real types (`date`, `boolean`); delete the `active` literal; URIs where FDA or HL7 defines them |
| LOINC `Copyright` (string) and `copyright` (code, never reported, filter-only) | two properties that differ only by case | rename the filter-only one `copyright-holder` |

### C. Fine as written

`format`, `languages`, `titles`, `edition`, `moduleDependencies`, `derived-by-importer`, `ix.ix_order.*.reached`, `ix.ix_key.*.stats`, `expansionOrder` (values `ids` / `stored`), `lookupName`, `lookupCopyright`, `lookupDefinition`, `expansionLimit`, `generalizesExcludesSelf`, `displayRegex`, `versionFormat`, `inactiveDesignations` (value `plain` could be `asActive`).

Catalog: `code`, `uri`, `display`, `shape`, `role='status'`, `fhir_type`, `subject_kind`, `subsumption`, `closure_from`, `filterable`, `inverse_of`, `ordered`, `report`, `reported_as`, `also_asked_as`, `true_value`, `default_value`, `match_display`, `name_any_case`, `value_system`, `fields`, `concept_id`.

Minor: SNOMED's is-a is code `116680003` with `reported_as = parent`, while LOINC and ICD-11 use code `parent`. `subsumption = 1` already says it, and the reader renames the hierarchy row to `parent` anyway (`provider.js:1467`).

---

## 4. The ten worst

1. **`behaviour.domain = "SUPPRESS"`** (A1). Presence of an RxNorm flag stands for "in the current release". The same proxy is repeated in `ix_word.names.conceptsWith` and in the status derivation. Enumerated codes escape it, and the doc does not say so. In the dumped file the companion `deprecatedStatus` is inert. Fix: `statusMeaning = {"archived": {"deprecated": true, "selectable": false}}` over the stored status.
2. **`textSearch = "rxnorm"`** (A2). A name hiding the RxNorm rules TTY ≠ SY and domain-only, hard-coded in both readers. Fix: a parameterised search with those rules as data.
3. **`displayDesignation = "distinct"`** (A3). The value means the opposite of the word. Rust's `first` also has a hidden SY exception that JS lacks. Fix: `designationRepeatingDisplay`, absorbing `plainDesignationIsDisplay`.
4. **`propertyUris`** (A6). Named as a URI table; actually the whitelist and order of properties in `property=*` expansions. Its data also gives one URI to two properties. Fix: `expansionAllProperties` as a code list.
5. **`lookupOrder` copied from LOINC into NDC, UNII, CPT and ICD-11** (A5). A default from one system, frozen as data. Its `concept` field means "code-valued". Fix: per-system orders only; rename `concept` to `codeValued`.
6. **`filter_ops` NULL = "the server's rule for the system", plus `behaviour.filters`** (A10). Per-system rules by design, and two places for one idea. Readers still dispatch filters by system URI. Fix: explicit ops on every filterable row, and filter rows for computed filters.
7. **`behaviour.aliases`** (A7). Three unrelated facts under a misleading name; for NDC they are not aliases at all. Fix: put them on the identifier scheme's catalog row.
8. **`versionAlgorithm = "date"` / `"natural"` / `"url"`** (A8). FHIR words that all behave as prefix match. `url` is not a FHIR code and switches on partial-version resolution. Fix: `versionMatch` + `partialVersion`.
9. **`distinctDesignationTexts` vs `keepDuplicateDesignations`** (A4). One idea, two names, opposite polarity, and a different default per operation. Fix: `duplicateDesignationTexts = {lookup, expansion}`.
10. **Storage helper codes (`Answer|answers-for`, `X@RN`, `AUI:...`) and `wildcard` on RxNorm** (A9, A12). Internal artifacts look like real properties; the reader filters on `@` by code; ECL-only flags are set where there is no ECL. Fix: `property.internal`, plain helper names, and `ecl_attribute`.

Runners-up: `implicitMaps.used = "to-"` (A11), `item_use.reported_as` (A13), `declaresProperties`, `preferredForLanguage`, the reader-dependent `value_any_case` and `selects_members`.

---

## 5. Naming and shape rules for the whole format

1. **State the fact, not a proxy for it.** Never select concepts by "has any row of property X". Store the marker (a status meaning, an id range, a boolean) and name it after what it means.
2. **No hidden system rules inside a named value.** If a named algorithm (`textSearch`, `implicitValueSets`) needs a system's property codes or values (TTY, SY, LP), those go into the key as data. Code holds only the procedure.
3. **Use FHIR words with FHIR meanings only.** Use `versionAlgorithm` only with FHIR codes and FHIR semantics; `url` for `code_system.uri`; `filter` / `operator` / `value` as in `CodeSystem.filter`; designation `use`; concept `status` / `inactive` / `deprecated`. Never reuse a FHIR word for something else (`domain`, `concept` in `lookupOrder`).
4. **One idea, one key, one shape.** Merge designation dedupe (2 keys), display-vs-designation (2 keys), whole-system include (2 keys), filter whitelist (catalog + `behaviour.filters`), stored order (`stored` vs `rank`). Use a single object keyed by operation where the answer differs per operation (`{"lookup": ..., "expansion": ...}`).
5. **Positive names; values that say the action.** Prefer `expansionDeclaresProperties: true` to `declaresProperties: false`; `keep` / `drop` / `asActive` to `plain` / `distinct`. A value must never read as the opposite of its effect.
6. **NULL never means "the reader decides".** Every column default and every absent-key default must be a fixed, system-independent answer. A system that needs something else writes it.
7. **Importers write only names their system has.** No copied tables from another system; a value that is a no-op is not written. The builder should reject rank, filter or property names that are not in the catalog.
8. **Put a fact on the thing it describes.** Facts about an identifier scheme go on its catalog row; facts about a use go on its `item_use` row; reported uses go on the items. `behaviour.*` is for whole-system answers only.
9. **No internal artifacts in public namespaces.** Helper properties are marked `internal`, have plain codes, and use no `|`, `@` or `:` syntax that readers parse.
10. **Name an index or engine flag after its engine.** `ecl_attribute`, not `wildcard` / `refinable`; `links_only_when_named`, not `named_links`.
11. **A key is not "in the format" until both readers obey it.** Today several catalog columns are written but ignored by JS (`value_any_case`, `selects_members`, `linkOrder` for LOINC and RxNorm). Some keys are refused by JS (`aliases`, `keepDuplicateDesignations`, `implicitMaps.used`, grammar `icd11`, `implicitValueSets` `omop`). One key exists only in Rust (`unknownCodeVersion`). Each such case should be listed in the README next to the key.
12. **The builder refuses a key whose dependency is missing.** For example, `deprecatedStatus` (or its replacement) without a `role='status'` row, as in the dumped RxNorm file.

---

## 6. What was verified in code vs taken from docs

- **Verified in JS code** (file:line cited above):
  - domain application, including enumerated codes escaping it;
  - the rxnorm search's TTY/SY rule;
  - displayDesignation, dedupe and preferredForLanguage logic;
  - lookupOrder's `concept` = valueCode;
  - versionAlgorithm prefix matching;
  - `filter_ops` NULL handling in the RxNorm dialect;
  - `dialectFor` by URI;
  - the `@` exclusion;
  - `wildcard` being ECL-only;
  - the keys JS refuses;
  - `selects_members` / `value_any_case` unused.
- **Spot-checked in Rust:**
  - domain_ids and rx_searchable (TTY, SY);
  - displayDesignation `first` skipping SY (`facts.rs:1828-1833`);
  - URI-keyed LOINC/RxNorm filter names (`edition.rs:1381-1396`);
  - `value_any_case` / `selects_members` honoured;
  - `propertyUris` use;
  - `unknownCodeVersion`;
  - importer comments showing the copied LOINC `lookupOrder`;
  - RxNorm status derived from SUPPRESS.
- **Inferred, not run:**
  - that `lookupOrder` is a no-op for NDC, UNII and CPT;
  - that `displayLanguage` equals `code_system.default_language` (code_system rows were not dumped);
  - whether Rust also lets enumerated codes escape `domain`;
  - that the dumped RxNorm file is stale (no `status` row), which I infer from the dump plus both current importers writing that row.
