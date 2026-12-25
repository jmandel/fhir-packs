# tx-terminology/1, revision `fhir-reading`: specification

Status: normative text for two independent implementations (the Rust server and its `tx-import`,
and the JS reader and importers of the `sqlite-v2` branch). It implements the owner-approved
proposal `docs/review/format-round4-proposal.md` with the owner's later decisions (upstream habits
in one meta key `compatibility`; LOINC and OMOP status readings stated the FHIR way and the
upstream answer kept by `compatibility`). Where this document and the proposal differ, this
document wins; section 13 says why for each difference.

Words: MUST, MUST NOT, SHOULD as in RFC 2119. "Reader" is any server reading a file; "writer" is
an importer, `tx-import upgrade`, or any tool that finishes a file; "verifier" is `tx-import verify`
and `verify.js`. "Today" means Rust main `d64c5de` and the JS branch `sqlite-v2-format-round2`
(`be5ca218`/`5dff8215`) on the files in `editions-t1r2/`. "Oracle" is the upstream providers in
`task160/js/tx/cs/`. Evidence (file:line, queries) is in the notes of task 207
(`.agent-scratch/fhirsmith-next/task207/notes/`) and quoted in section 12 where a decision rests on
it. Anything marked **not checked** was inferred from reading code and not confirmed by a query or
a run.

Design rule for every section: the tables hold source material under the source's names; the FHIR
reading is metadata with one shape for every terminology; derived data is labelled and a tool can
rebuild it; what needs an algorithm is named. A reader has no table, fallback or branch by code
system URI or name. A reader obeys every key and column it accepts, or refuses the file.

## Contents

1. Identification and refusal
2. Layers and derived data
3. Schema: tables and columns
4. Meta keys
5. Reader rules
6. `compatibility`
7. Per-system content
8. Where every existing key and column goes
9. Upgrade
10. Verifier contracts
11. Answer changes this revision makes
12. Resolutions
13. Differences from the proposal
14. Not settled, not checked

## 1. Identification and refusal

- meta `format` stays `tx-terminology/1`; `PRAGMA user_version` stays 1.
- meta `requires` MUST be exactly `["identifier-text", "fhir-reading"]` in a file of this revision
  (order as written; a reader accepts either order).
- `fhir-reading` is the marker of this revision. Its meaning: the file has the tables, columns and
  meta keys of this document, and no `behaviour.*` key.
- A reader of this revision MUST refuse a file whose `requires` lacks `fhir-reading`:
  `<path>: a terminology file written before the fhir-reading revision; upgrade it with tx-import upgrade`.
  There is no path for older files in any reader.
- An earlier reader refuses a file of this revision because it does not know the feature
  `fhir-reading` (Rust `file_facts.rs:280-289`, JS `meta.js:187-190`: both refuse an unknown
  feature).
- A reader of this revision MUST refuse a file that has any meta key starting with `behaviour.`, or
  any of the removed keys `linkOrder`, `searchTieBreak`, `propertyUris`, `ix.ix_word.names`, or any
  of the removed columns of section 3 (a writer bug, not an old file: old files lack the marker).
- The rest of the meta rule is unchanged: unknown meta keys are ignored; a known key with a
  malformed value refuses the file, naming key and value; `provenance.*` is never read; writers
  refuse to finish a file with a key not in their list.
- A reader that does not implement a value this document allows (for example a `grammar` it has no
  code for) MUST refuse the file and name the key and value. It MUST NOT read the file with that key
  ignored.

## 2. Layers and derived data

| layer | tables, columns, keys | who writes | rebuildable |
|---|---|---|---|
| source material | `concept` (`id`, `cs_id`, `code`), `item` (all but `rank`), `link`, `literal`, `identifier`, `record`, `mapping`, `value_label`, `resource`, `node_extra`, `code_system` | importer | no |
| FHIR reading | `property` (reading columns), `property_member`, `item_use`, `filter`, meta `conceptStatus`, `expansionLimits`, `order`, `search`, `version`, `implicitValueSets`, `implicitMaps`, `grammar`, `compatibility`, `displayContexts`, `titles`, `languages` | importer | no |
| derived | `concept.active`, `concept.display`, `item.rank`, the id order (active concepts first), every `ix_*` table, meta `ix.*`, `integrity` | builder (`ix_order`, `ix_key` rows named in `derived-by-importer`: importer) | yes |
| named procedures | `grammar` values, `search` scoring `text-match/1`, stemmer names in `ix.ix_word.stemmers`, SNOMED CT display ranking from `displayContexts` | code | n/a |

Rules:

- `concept.active` is derived when any `conceptStatus` entry (section 4.1) gives any value the
  meaning `inactive`; it is then computed by section 5.1 and a verifier checks it. When no entry
  gives `inactive`, `concept.active` is source material (SNOMED CT: the RF2 concept row's flag;
  ICD-11, CPT, UNII: every concept active).
- `concept.display` stays derived by the importer's own procedure (section 12, R-display-rank).
- Concept ids: 1..N, active concepts 1..A first (unchanged contract). A change of `concept.active`
  (a `conceptStatus` or `compatibility.statusReadingsIgnored` edit) requires a rebuild that
  renumbers concepts and rewrites every table that holds a concept id (section 9.3).

## 3. Schema: tables and columns

Only tables that change are given. Every other table of `tx/importers/sqlite-v2/schema.sql` stays
as it is (`code_system`, `meta`, `concept`, `item`, `link`, `identifier`, `record`,
`value_label`, `mapping`, `resource`, `node_extra`, `property_member`, every `ix_*` table, every
index).

### 3.1 `property`

```sql
CREATE TABLE property (               -- one row per source property, relation, scheme; plus FHIR-reading rows
  id INTEGER PRIMARY KEY, cs_id INTEGER NOT NULL,
  code TEXT NOT NULL,                 -- the source's name
  fhir_code TEXT,                     -- the name it is reported under and asked for by; NULL: code
  also_asked_as TEXT,                 -- JSON list of further names a $lookup / expansion request may use; NULL: []
  uri TEXT, display TEXT,             -- as CodeSystem.property.uri / description
  concept_id INTEGER,
  shape TEXT NOT NULL,                -- link | literal | both | identifier | record | union
                                      -- | item-use | mapping | reading   (the last three: section 3.1.1)
  role TEXT,                          -- NULL | 'language' | 'status'
  fhir_type TEXT,                     -- CodeSystem.property.type of its values
  subject_kind TEXT,
  subsumption INTEGER NOT NULL DEFAULT 0,
  closure_from INTEGER,
  refinable INTEGER NOT NULL DEFAULT 0,
  wildcard INTEGER NOT NULL DEFAULT 0,
  inverse_of INTEGER,
  by_target INTEGER NOT NULL DEFAULT 0,
  by_subject INTEGER NOT NULL DEFAULT 0,
  ordered INTEGER NOT NULL DEFAULT 0,
  lookup TEXT NOT NULL DEFAULT 'default',     -- 'default' | 'named' | 'never'
  expansion TEXT NOT NULL DEFAULT 'asked',    -- 'asked' | 'always' | 'never'
  lookup_rank INTEGER,                -- place among the properties $lookup lists; NULL: after every ranked row
  expansion_rank INTEGER,             -- place in an expansion that asks for '*'; NULL: see 5.4
  true_value TEXT,                    -- reported as a boolean: true when the value equals this
  presentation TEXT,                  -- JSON {value?, parts?}: how a value is reported (table below)
  value_system TEXT,                  -- unchanged: an identifier scheme's values are codes of this system
  internal INTEGER NOT NULL DEFAULT 0,        -- 1: storage only; never reported, declared or a filter's name (a filter row may read it)
  alias_parameter TEXT,               -- identifier rows only: section 5.10
  alias_extension TEXT,               -- identifier rows only: section 5.10
  alias_literals TEXT,                -- identifier rows only: JSON {fhir_code: template}; section 5.10
  fields TEXT,                        -- unchanged (record shape)
  UNIQUE (cs_id, code)
);
```

Removed columns (a file of this revision MUST NOT have them): `filterable`, `filter_ops`, `report`,
`reported_as`, `named_links`, `name_any_case`, `value_any_case`, `default_value`, `match_display`,
`selects_members`. Also gone for good (already unwritten): `n_rows`, `target_kind`.

Column values and contracts:

| column | allowed | NULL / default means | verifier checks |
|---|---|---|---|
| `fhir_code` | non-empty text | the `code` | `fhir_code` (or `code`) unique among rows with `internal = 0` and `shape` not `record`, except rows sharing one `fhir_code` by design: none in this revision |
| `also_asked_as` | JSON list of distinct non-empty strings | `[]` | no name equals another row's `fhir_code`/`code` |
| `lookup` | `default`, `named`, `never` | `default` | value in list |
| `expansion` | `asked`, `always`, `never` | `asked` | value in list |
| `lookup_rank`, `expansion_rank` | integer >= 0 | unranked | |
| `true_value` | text | reported with its own value | |
| `presentation` | JSON object with only `value` and `parts`: `value` one of `code`, `string`, `display`, `coding`; `parts` a list of `description` (the target's display, or the literal value's `value_label`), `code-display` (the display of the concept whose code is the property's `code`), `partCode` (the target's code), `equivalence` (a `mapping` row's `relationship` as the subproperty `equivalence`), `version` (the Coding of a `mapping` row carries the row's `version`, when it has one) | the value as its shape and `fhir_type` give it, no parts | the members and words of the list; `equivalence` and `version` only on `shape = 'mapping'` |
| `internal` | 0, 1 | 0 | `internal = 1` implies `lookup = 'never'` and `expansion = 'never'`, no `filter` row has its `code` as its name (a row may read it: RxNorm `AUI:<name>`), no `uri` |
| `alias_*` | text / JSON object | absent | only on `shape = 'identifier'`; at most one row with any `alias_*` set |
| `shape` | the nine values | | `item-use` rows are named by exactly one `item_use.as_property`; `reading` rows: section 3.1.1 |
| `role` | `language`, `status` | none | at most one `status` row; its shape is `literal` |
| `fhir_type` | a CodeSystem.property.type | `code` | a `date` value is reported as `valueDateTime` (a `$lookup` or expansion property value has no date type; sqlite-v2 `_literalValue`) |

#### 3.1.1 The three shapes without rows of their own

A writer stores `subject_kind` `concept` on the rows of these shapes it adds (the values are
concepts' values), whether or not the file has values for them; readers do not read
`subject_kind`.

- `item-use`: the property's values are the texts of the active items whose use has
  `item_use.as_property` = this row's `code`. Value: the item text; part `language`: the item
  language. Order: item `rank` (NULL last), then item id. (LOINC `RELATEDNAMES2`.)
- `mapping`: the property's values are the `mapping` rows whose `property_id` is this row. Value: a
  Coding (`system`, `code`, `display`); order: `system`, then `code` (binary text). (ICD-11
  `source`, OMOP `source-concept-code`, LOINC's twelve map keys.) The Coding has no `version`
  unless the row's `presentation` has the part `version`: then it carries `mapping.version` when
  the row has one (LOINC: 7,128 of 2.83's 14,863 map rows; ICD-11 `source` rows all have
  `2026-01`, which today's answers leave out, so ICD-11 has no part). With the part
  `equivalence`, each value carries the subproperty `equivalence` (parts `code` = `equivalence`,
  `value` = the row's `mapping.relationship` as a code). LOINC's `$lookup` lists its maps with
  both (cs-loinc.js:465-494).
- `reading`: a FHIR status property computed from `conceptStatus`. `code` MUST be `inactive`,
  `deprecated` or `notSelectable`; `fhir_type` `boolean`. A concept has the value `true` when the
  reading (section 5.1) gives it that meaning, and no value otherwise. (ICD-11 MMS, ICF and
  Foundation `notSelectable`.)

### 3.2 `item_use`

```sql
CREATE TABLE item_use (use_id INTEGER PRIMARY KEY, system TEXT, code TEXT NOT NULL, display TEXT,
  role TEXT,                          -- NULL | 'fsn' | 'synonym' | 'display'
  as_property TEXT,                   -- code of a property row of shape 'item-use'; NULL: designations
  language_display_rank INTEGER);              -- order among the kinds that give a display in a requested language; NULL: none
```

Removed: `reported_as`. Renamed value: role `name` becomes `display` (same meaning).

| column | meaning | readers use it for |
|---|---|---|
| `role` `fsn` | the kind is a fully specified name | SNOMED CT `display regex` over designations; validate alternatives (5.2) |
| `role` `synonym` | the kind is a synonym | the same |
| `role` `display` | the kind's texts are accepted as a display | validate alternatives (5.2) |
| `as_property` | the kind's items are not designations; they are the values of that property | 5.2, 5.4 |
| `language_display_rank` | the kind gives the display in a language other than the stored display's | 5.2.4 |

Verifier: `role` in the list; `as_property` names an `item-use` row; at most one use per
`as_property` value.

### 3.3 `filter` (new)

```sql
CREATE TABLE filter (                 -- CodeSystem.filter, complete: a filter that is no row is not understood
  id INTEGER PRIMARY KEY,             -- order in which CodeSystem.filter lists them
  code TEXT,                          -- the filter's name (exactly one of code / code_pattern)
  code_pattern TEXT,                  -- a regular expression (full match) a name may match instead
  code_any_case INTEGER NOT NULL DEFAULT 0,   -- 1: the name may be written in any case
  description TEXT,                   -- CodeSystem.filter.description
  operators TEXT NOT NULL,            -- JSON list of FHIR filter operators
  reads TEXT NOT NULL,                -- JSON string or list of strings: what the filter reads (5.5)
  allowed_values TEXT,                -- JSON list of the only values accepted, or the string "codes"; NULL: any
  value_prefix TEXT,                  -- every value must start with this; it is removed before matching
  value_case TEXT NOT NULL DEFAULT 'any',     -- 'any' | 'exact': how a value matches a stored literal value
  value_as_display INTEGER NOT NULL DEFAULT 0,-- 1: a value may also be a link target's display or a literal's value label
  where_literal TEXT,                 -- JSON {property code: value} that must also hold
  then_link TEXT                      -- a link property code: the result is the targets of these links from what was read
);
CREATE INDEX filter_code ON filter(code);
```

The proposal's column names `values`, `where` and `then` are SQL keywords; they are
`allowed_values`, `where_literal` and `then_link` here.

Contracts (verifier):

- exactly one of `code`, `code_pattern` is set; `code_pattern` compiles as a regular expression;
- `operators` is a non-empty JSON list of distinct FHIR filter operators (`=`, `is-a`,
  `descendent-of`, `is-not-a`, `regex`, `in`, `not-in`, `generalizes`, `child-of`,
  `descendent-leaf`, `exists`) and `of`; `of` is not a filter operator: it offers VCL `of` and
  set-valued `in` on the row (5.5.5), and a filter `n of x` is never understood by it;
- two rows with the same `code` have disjoint `operators` (LOINC `answers-for`), or share
  operators other than `exists` and have `value_prefix` values no value has both of (both set,
  neither starts with the other: RxNorm `CUI:` and `AUI:`);
- a union's members (through nested unions) are all identifier rows or none;
- every element of `reads` is a property `code` of the served system, one of `concept`,
  `inactive`, `display`, `designations`, `grammar`, or a capture reference `{1}` (only on a
  `code_pattern` row whose pattern has a group); `grammar` needs meta `grammar`;
- `then_link` names a link property; `where_literal` names literal properties;
- no row is named by an `internal` property's `code` (a row may read one).

### 3.4 `literal`: column `seq` (new)

```sql
CREATE TABLE literal (
  subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, group_id INTEGER NOT NULL,
  value NOT NULL, active INTEGER NOT NULL,
  seq INTEGER,                        -- source order among the subject's values of the property; NULL as 0
  PRIMARY KEY (subject_id, property_id, group_id, value, active)
) WITHOUT ROWID;
```

`seq` is to literals what `link.seq` is to links: the order the source lists a concept's values
in, read through the word `stored` of `order.literals` (4.3), NULL read as 0. `group_id` stays
the role group (SNOMED CT concrete values). A writer of this revision creates the column; a file
written before it was added has no `seq`, and a reader reads the column only for
`order.literals` `stored`, so such a file is read as before and MUST NOT name that word
(verifier, section 10). NDC is the only file that writes it (7.6).

## 4. Meta keys

Every value below is JSON. Absent keys have the stated default. A reader refuses a malformed
value. No key has a `behaviour.` prefix.

| key | default when absent | section |
|---|---|---|
| `conceptStatus` | `[]` | 4.1 |
| `expansionLimits` | `{}` | 4.2 |
| `order` | `{}` (each member its default) | 4.3 |
| `search` | absent: the system has no text search | 4.4 |
| `version` | `{"match": "exact"}` | 4.5 |
| `implicitValueSets` | `[]` | 4.6 |
| `implicitMaps` | `{}` | 4.7 |
| `grammar` | absent: plain codes | 4.8 |
| `compatibility` | `{}` | 6 |

Kept unchanged: `format`, `requires`, `languages`, `displayContexts`, `moduleDependencies`,
`edition`, `titles`, `derived-by-importer`, `integrity`, `ix.ix_word.format`,
`ix.ix_word.stemmers`, `ix.ix_order.<name>.reached`, `ix.ix_key.<name>.stats`, `provenance.*`.

### 4.1 `conceptStatus`

```json
[{"property": "<literal property code>", "values": {"<source value>": ["<meaning>", ...], ...}}, ...]
```

- `property` names a `literal` row. Its stored values are compared exactly (binary text).
- meanings: `inactive`, `deprecated`, `notSelectable` (FHIR's concept properties) and `unlisted`
  (section 5.1). Each list is non-empty, distinct.
- A value not named has no meaning. A concept with no row of the property has no meaning from that
  entry.
- At most one entry per property.

### 4.2 `expansionLimits`

```json
{"maxCodes": 1000, "wholeSystem": "refuse"}
```

| member | values | default | meaning |
|---|---|---|---|
| `maxCodes` | integer >= 1 | none | at most this many codes of the system are listed or walked by one expansion (5.8) |
| `wholeSystem` | `"list"`, `"refuse"` | `"list"` | `refuse`: an include of the whole system is refused as too costly (5.8) |

### 4.3 `order`

```json
{"expansion": ["stored"], "searchTies": ["display", "stored"], "links": ["stored", "property-id", "group", "code"], "literals": ["property-id", "group", "value"]}
```

Every member is a JSON list of words, compared left to right; a reader appends the member's final
tie (below) so the order is total.

| member | words | default | final tie |
|---|---|---|---|
| `expansion` | `id`, `stored`, `code` | `["id"]` | concept id |
| `searchTies` | `id`, `stored`, `code`, `code-number`, `display` | `["id"]` | concept id |
| `links` | `property-id`, `property`, `group`, `stored`, `code`, `code-number` | `["property-id", "group", "code"]` | property id, group, target code, target id |
| `literals` | `property-id`, `property`, `group`, `stored`, `value` | `["property-id", "group", "value"]` | property id, group, value |

Word meanings:

| word | concepts | links | literals |
|---|---|---|---|
| `id` | concept id | | |
| `stored` | the stored order: `ix_order` (5.6) | `link.seq` (NULL as 0); an inverse link takes the seq of the link it reverses | `literal.seq` (NULL as 0; 3.4) |
| `code` | code as binary (UTF-8 byte) text | target code as binary text | |
| `code-number` | code as an unsigned integer: shorter canonical digit strings first, then binary text (exactly equal to integer order for codes of digits without leading zeros; a code with non-digits compares as its leading digits, none = 0) | the same on the target code | |
| `display` | `concept.display` under the ICU root collation (Unicode CLDR root, default strength) | | |
| `property-id` | | property id | property id |
| `property` | | the property's `fhir_code` (else `code`) as binary text | the same |
| `group` | | `link.group_id` | `literal.group_id` |
| `value` | | | the value: numbers numerically, text as binary text |

`stored` for concepts requires `ix_order` `rank` and `ids` (contract, section 10).

### 4.4 `search`

Absent: the system has no text search. A `$expand` with a text `filter` on an include of this
system is refused with 422 `not-supported`, message id `TEXT_SEARCH_NOT_SUPPORTED`, text
`Text search is not supported for the code system '{system}'` (Rust `expand.rs:2656-2663,
2996-3035` today, by system URI).

```json
{"names": {"display": "en", "items": {"active": true, "designations": true, "includeUses": [null, "x"], "excludeUses": ["y"], "language": "en"}},
 "candidates": {"active": true, "hasLiteral": {"property": "TTY", "except": ["SY"]}},
 "codeMatch": "number-prefix",
 "codeHits": "first",
 "nameScore": "as-written",
 "shortlist": 200,
 "supplementsChooseLanguage": false}
```

| member | values | default | meaning (5.7) |
|---|---|---|---|
| `names` | object, members as today's `ix.ix_word.names` without `conceptsWith` and `counts`: `display` (language tag), `items` {`active`, `designations`, `includeUses`, `excludeUses`, `language`} | `{}`: no names (codes only) | which texts are names |
| `candidates` | object: `active` (bool), `hasLiteral` {`property`, `except`: list} | `{}`: every listed concept | which concepts may be hits |
| `codeMatch` | `text-prefix`, `number-prefix` | `text-prefix` | how the query matches codes |
| `codeHits` | `merged`, `first` | `merged` | code hits scored with name hits, or listed first |
| `nameScore` | `distinct-words`, `as-written` | `distinct-words` | whether a name's repeated words are removed before scoring |
| `shortlist` | integer >= 1 | absent | one-word queries are scored only for the concepts with the fewest distinct words |
| `supplementsChooseLanguage` | bool | `true` | whether an applied supplement's language can choose the search language |

The word index (`ix_word`) is built from `search.names` of the listed concepts only (the names of
unlisted concepts, 5.1, are left out, as the search's candidates are: 5.7.2 step 3); the counts row
is written exactly when `search.shortlist` is present. A file without `search` has no `ix_word` rows and no
`ix.ix_word.*` keys.

### 4.5 `version`

```json
{"match": "prefix", "partial": "/version/", "describe": "release-date"}
```

| member | values | default | meaning (5.9) |
|---|---|---|---|
| `match` | `exact`, `prefix` | `exact` | how a requested version matches this file's version |
| `partial` | a separator string | absent | a requested version names this file when the file's version starts with it followed by this separator |
| `describe` | `release-date` | absent | the version is described to people by `code_system.release_date` (`DD-Mon YYYY`) |

### 4.6 `implicitValueSets`

A JSON list of templates; absent: none. A template is one of:

```json
{"url": "http://loinc.org/vs", "include": {}, "name": "LOINC Value Set - all LOINC codes", "description": "All LOINC codes"}
{"url": "http://loinc.org/vs/{v}", "v": "^LP", "mustBeCode": true,
 "include": {"filter": [{"property": "ancestor", "op": "=", "value": "{v}"}]},
 "name": "LOINCValueSetFor{v_}", "description": "LOINC value set for code {v}: {display}"}
{"url": "http://loinc.org/vs/{v}", "v": "^LL", "mustBeCode": true, "enumerate": {"property": "LIST", "op": "=", "value": "{v}"},
 "name": "LOINCAnswerList{v_}", "description": "LOINC Answer list for code {v}: {display}"}
{"grammar": "fhir_vs"}
```

| member | meaning |
|---|---|
| `url` | the value set URL; `{v}` stands for the rest of the requested URL (any text, possibly empty) |
| `v` | a regular expression (search, not full match) `{v}` must match; absent: any |
| `mustBeCode` | `{v}` must be a code of the file, else the URL names no value set |
| `include` | the compose include (system and version are the file's), `{v}` substituted in every string |
| `enumerate` | instead of `include`: one filter whose selected concepts, in the filter's order, are listed as `include.concept` |
| `name`, `title`, `description` | the resource's texts: strings in which the reader substitutes `{v}`, `{v_}` (`{v}` with each `-` written `_`: cs-loinc.js:2254, 2266 `code.replace(/-/g,'_')`), `{display}` (the display of concept `{v}`) and `{version}` (the file's version); no other `{...}` placeholder is allowed; absent: the reader's own text |
| `grammar` | the file's grammar answers URLs of the form `<system or edition URI>?<value>...`; no other member allowed |

Templates are tried in list order; the first whose `url` and `v` match answers.

### 4.7 `implicitMaps`

```json
{"base": "http://loinc.org/cm/", "maps": [["http://snomed.info/sct", "sct"], ...], "used": "to-", "forwardOnly": true}
{"associations": [{"relation": "900000000000527005", "equivalence": "equal", "relationship": "equivalent"}, ...]}
```

- `base`, `maps`, `used`: unchanged from today's `behaviour.implicitMaps` (FORMAT-COMPAT.md
  "Round 3 behaviour keys"), and now obeyed by both readers (the JS reader implements `used`;
  section 11).
- `forwardOnly` (new; bool, default false): the maps translate this system's concepts into the
  other systems only; a `$translate` of a code of another system into this one finds nothing
  (OMOP: cs-omop.js `getTranslations`, :713, translates OMOP concepts only; Rust `maps.rs:50`
  today by system URI).
- A map `[system, key]` translates over the `mapping` rows of that `system`, whatever their
  `property_id`. How a mapping row is reported by `$lookup` is decided only by its `property_id`:
  the `mapping`-shape property row it points at (3.1.1), or not at all when NULL. (LOINC: one row
  per map key, as today's LOINC map properties; OMOP: `source-concept-code`, as Rust and the
  oracle today.)
- `associations` (new; SNOMED CT): each entry declares the map
  `<system>?fhir_cm=<relation>` over the active `record` rows of the relation `relation`
  (subject -> `record.target_id`), forward only, into the file's own system, with R4 `equivalence`
  and R5 `relationship`. Rows are read in `seq` order.

### 4.8 `grammar`

A grammar name (JSON string): `"snomed"`, `"icd11"`, `"cpt"`. Unchanged meaning (FORMAT-COMPAT.md
`behaviour.grammar`). A grammar defines: the expression syntax of codes, filters whose `reads` is
`grammar`, and the value checks section 5.5.6 assigns to it. `snomed` also names SNOMED CT's
display ranking from `displayContexts` and the `?fhir_vs` URL forms.

## 5. Reader rules

These rules are the same for every file. Nothing in them depends on a system URI or name.

### 5.1 Concept status

For a concept c, its **readings** are the union, over the entries E of `conceptStatus`, of
`E.values[v]` for each value v of c's `E.property` literal rows (active or not), minus the readings
`compatibility.statusReadingsIgnored` (section 6) lists for that property and value.

- **inactive** (c) iff `concept.active = 0`. When some entry of `conceptStatus` gives any value the
  meaning `inactive`, a writer MUST store `concept.active = 0` exactly for the concepts whose
  readings contain `inactive`, and a verifier checks it. Otherwise `concept.active` is source
  material.
- **deprecated** (c) iff its readings contain `deprecated` and c is not inactive. (Today both
  readers report deprecation only for active concepts: Rust `validate.rs:1543-1560`, JS workers
  `validate.js:1349-1356`; an inactive concept's status text wins in expansions.)
- **notSelectable** (c) iff its readings contain `notSelectable`. It is the concept's `abstract` in
  `$lookup` and `$validate-code`, and `excludeNotForUI` drops it from whole-system includes.
- **unlisted** (c) iff its readings contain `unlisted`. An unlisted concept:
  - is found by `$lookup`, by `$validate-code` against the code system, by a compose include that
    lists it by code, and by an include of the whole system in `$validate-code` (membership by
    locating the code);
  - is never in a whole-system include of `$expand`, a filtered include (expansion or membership
    test), a count of the system's concepts (`CodeSystem.count`, total), a hierarchy walk, or a
    text-search candidate set.
- Status text of c: the value of c's `role = 'status'` literal as stored (LOINC `ACTIVE`
  included); else `inactive` when c is inactive; else none. (The oracle's `getStatus`; the
  `NotStated` exception of Rust `typed_bulk.rs:105,230` goes: no file stores `NotStated`. No
  SNOMED CT file has a `role = 'status'` row, so its answers are unchanged.) Where an operation
  reports the text is the operation's rule, not the file's:
  - an expansion row's `status` property: the status text unless it equals `active` (ASCII
    case-insensitive); with none reported and c deprecated (5.1), `deprecated` (oracle
    `tx/workers/expand.js:479-484`, `#addDetails`);
  - `$validate-code`: for an inactive concept, the `status` parameter is the status text unless
    it is `inactive` (oracle `tx/workers/validate.js:682` takes it from `cs.getStatus`,
    `:1523-1530` reports it); the `INACTIVE_CONCEPT_FOUND` text names the status text.
- `$lookup` lists the `inactive` property and `abstract` as today; a `reading`-shape row places
  `notSelectable` among the properties (5.4); without one, `notSelectable` is appended after the
  properties when c is notSelectable, or `*` or `notSelectable` is asked for (Rust
  `lookup.rs:704-714`, upstream `lookup.js`).
- Bitmaps: a reader may compute the deprecated, notSelectable and unlisted sets as the union of
  the `ix_set` kind 5 sets of the named values (a property named by `conceptStatus` has kind 5
  sets: section 10).

### 5.2 Designations and display

#### 5.2.1 The designation list D(c)

1. Take c's items with `kind = 0` or `use_id IS NOT NULL`, whose use (if any) has no
   `as_property`, in order of `item.rank` (NULL last), then item id. Both active and inactive items
   are taken.
2. Each becomes a designation: value = the item text, language = the item's `language`, use = the
   use's Coding (`system`, `code`, `display`) when the item has a use and
   `compatibility.designationUse` is `source`; else, when `item.preferred = 1`, the use
   `http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra#preferredForLanguage`; else no use.
   An inactive item's designation carries status inactive (the R5 extension / part as today for
   SNOMED CT) and its text is a retired display for `$validate-code`.
3. `compatibility.displayDesignation` (section 6):
   - `none` (default): D(c) is the list of step 2.
   - `once`: put the display designation (5.2.2) first; drop every later designation whose text
     equals the display; keep only the first designation of each text.
   - `always`: put the display designation first and keep every designation of step 2.
4. A grammar may refine languages from its own release facts: `snomed` tags each designation with
   the dialect its language reference set gives (`displayContexts`), as both readers do today
   (R `facts.rs:364-412`, J `snomed.js:144-237`).

#### 5.2.2 The display designation

Value `concept.display`; use `preferredForLanguage`; language: `code_system.default_language`,
else `en`. No item is consulted: an item equal to the display may be in another language (LOINC
2.83 part LP7786-9 "CHEM" has a `cs-CZ` PartName equal to its display; upstream answers
`en-US`). On the built files: `en-US` for LOINC 2.81-2.83 and RxNorm, the two files that list it
(`displayDesignation` `always` / `once`); SNOMED CT, CPT, NDC, OMOP, UNII and ICD-11 list no display
designation (`displayDesignation` `none`). UNII lists its names as stored: the first of them is the
display, none has a use (cs-unii.js: `Unii.Display` is NULL on every row of the source, so only the
`UniiDesc` names are listed).

#### 5.2.3 Definitions

The `$lookup` `definition` is the text of c's first item with `kind = 1` and `preferred = 1`
(index `item_definition`), unless `compatibility.lookupOmitsTextDefinitions` is true. A `kind = 1`
item with a use is also a designation (step 1).

#### 5.2.4 Display in a requested language

`concept.display` is the display. When a request asks for display languages, and some use of the
file has `language_display_rank`, and not every requested language matches the stored display's language
(5.2.2) by primary subtag: the candidates are the display designation, then c's items whose use has
`language_display_rank`, ordered by `language_display_rank` then step 1 order. For exact matching, then for matching
by primary subtag, and for each requested language in request order, the first candidate in that
language is the display. No match: `concept.display`. (JS `provider.js:470-488` today with a
hard-coded LOINC list; Rust `catalog.rs:2057-2075` defers to the stored display except for LOINC in
a non-English language.) Files without `language_display_rank`: `concept.display`, except where the
grammar ranks displays (SNOMED CT: `displayContexts`, unchanged).

#### 5.2.5 `$validate-code` display check

A display is valid when it equals, ignoring case, `concept.display` or a designation of D(c) in a
requested language (primary subtag). The alternatives an error lists are the designations of D(c)
with no use, with use `preferredForLanguage`, or whose use has role `display`, `fsn` or `synonym`.
Inactive designations are retired displays.

#### 5.2.6 Items reported as properties

The items of a use with `as_property` are not designations; they are the values of the
`item-use` property row of that code (3.1.1), reported by 5.4.

### 5.3 Upstream-copy steps in `$lookup`

Placed by `compatibility` only (section 6): the copyright (`lookupListsCopyright`) right after the
designations; then the typed designations (`typedDesignationsInLookup`); then the properties.

### 5.4 Properties

#### 5.4.1 Which rows are reported

- A row with `internal = 1` or `shape = 'record'` or `role = 'language'` is never reported.
- `$lookup`: with no `property` parameter, every row with `lookup = 'default'` that has a value
  for c; with `property` parameters, the rows whose `fhir_code` (else `code`) or an
  `also_asked_as` name equals a requested name (ASCII case-insensitive), and with `*` every row
  with `lookup` `default` or `named`. `lookup = 'never'`: never.
- Expansion rows: the rows requested by name or `*` with `expansion` `asked` or `always`, plus
  every `always` row; `expansion = 'never'`: never.
- A row is reported under its `fhir_code` (else `code`). With `true_value`, the value is
  `valueBoolean` true when the stored value (a link's target code, a literal's value) equals
  `true_value`, else false. `presentation` (3.1) shapes the value and its parts.
- The links of a property are reported only when the property is reported; there is no separate
  rule for closure sources or `both` shapes (`named_links` is gone; closure sources such as LOINC
  `ancestor` have `lookup = 'never'`, `expansion = 'never'`).

#### 5.4.2 `$lookup` order: one comparator

Every reported value v (of property row p) gets the key, compared in order:

1. `p.lookup_rank` ascending; unranked rows after every ranked row;
2. the value's kind: link (including inverse links) 0, literal 1, any other shape (`identifier`,
   `mapping`, `item-use`, `reading`, union members) 2;
3. links: `order.links`; literals: `order.literals`; identifier values: `fhir_code`, then value;
   mapping values: system, then code; item-use values: item rank, then item id;
4. finally the property's `fhir_code` and the value as binary text.

`compatibility.lookupRankWhenConceptHas` (section 6) changes a row's rank for some concepts (NDC).

The comparator replaces `behaviour.lookupOrder` (ranks, `concept`, `other`, `byCode`), Rust's
system-keyed sorts (`lookup.rs:589-703`), the SNOMED CT `concrete` key, the LOINC parent/child seq
case and the JS adapters' orders (`provider.js:725-855`, `snomed.js:259-340`).

#### 5.4.3 Expansion order and declarations

- Named properties: in request order.
- `*`: rows with `expansion_rank` by it; then the other rows in the order of 5.4.2.
- An expansion that lists properties declares (`expansion.property`) each listed row that has a
  `uri`, with that `uri`, unless `compatibility.expansionDeclaresProperties` is false.

### 5.5 Filters

#### 5.5.1 Finding the row

A filter (property name n, operator op, value) is understood when a `filter` row has `code` = n
(or, with `code_any_case`, equal to n ignoring ASCII case), or a `code_pattern` that matches all
of n, and its `operators` contains op. Several rows may match by name; the one whose operators
contain op is used, or, where several rows of one `code` take op (told apart by `value_prefix`,
3.3), each value is read by the row whose prefix it has (5.5.2). No row: `FILTER_NOT_UNDERSTOOD`, 422, text
`The filter "{n} {op} {value}" is not understood or supported`. Filter names never come from
`property.also_asked_as`.

#### 5.5.2 Values

- `in`, `not-in`: the value is a comma-separated list; items are trimmed, empty items dropped; at
  least one item must remain, else not understood. Every other operator: one non-empty value.
- `exists`: the value must be `true` or `false` (exact), else not understood.
- `allowed_values` a list: every value must equal one element exactly, else not understood;
  `"codes"`: every value must be a code of the file, else not understood.
- `value_prefix`: every value must start with it, else not understood; it is removed before
  matching. Where several rows of one name take op, a value is read by the row whose prefix it
  has; a value with none of their prefixes is not understood; `in` is the union of each row's
  selection of its values, `not-in` the listed concepts minus it (RxNorm `has_ingredient in
  CUI:161,AUI:828`).

#### 5.5.3 What a row reads

The selection S for one value x (`in` = union over the values; `not-in` = the listed concepts minus
the `in` selection):

| `reads` | `=` | `in` / `not-in` | `exists` | `regex` | hierarchy operators |
|---|---|---|---|---|---|
| a link property (or union, inverse) | concepts with a link to the concept coded x; with `value_as_display` also to every concept whose display equals x ignoring case | union / complement | concepts with / without a row | concepts with a link whose target's display matches | n/a |
| a literal property | concepts with a value equal to x (case by `value_case`), or, with `value_as_display` and `value_label` rows, whose value's label equals x ignoring case | as `=` | with / without a row | the stored values (labels instead, where the property has `value_label` rows) | n/a |
| an identifier property, or a union whose members are all identifier rows | the subjects of its identifiers whose value is x (a union: of each member's) | union / complement | concepts with / without an identifier of the scheme (not a union) | | |
| `concept` | the concept x | `in`: a concept that defines a record relation contributes its members, none when it has no active ones; one whose relation has role `language` (members are items) is refused, 400 `invalid` (`vs-invalid`), "The members of reference set {x} are descriptions, not concepts, so concept {op} cannot be evaluated for it", as ECL `^` is for it (a validation reports the filter as not understood) | | the code | `is-a` (x and its descendants), `descendent-of`, `is-not-a`, `descendent-leaf`, `child-of`, `generalizes` (ancestors and x): by the `subsumption` property and its `closure_from` |
| `inactive` | `true`: inactive concepts; `false`: active ones | | | | |
| `display` | `concept.display` equals x | as `=` | | `concept.display` matches | |
| `designations` | | | | some active designation whose use has role `fsn` or `synonym`, in the request's text-search language (5.7.1), matches | |
| `grammar` | the grammar defines it | | | | |
| `{1}` | as the property whose `code` is the captured text; no such property, or a shape other than link, literal, both, union, identifier: nothing | | | | |

- A list `reads` is the union of its elements' selections.
- `regex`: the value is a regular expression matched against the whole text (anchored
  `^(?:x)$`), case-sensitive.
- `both`: the link half for a value that is a code of the file, the literal half otherwise (JS
  `bothValues` today).
- `where_literal`: S is intersected with the concepts that have each named literal value (exact).
- `then_link` P: S becomes the targets of the P links of the concepts of S. Order: a row whose
  `reads` names a property (LOINC `answers-for`) lists the concepts of S in `order.expansion`
  order (5.6; LOINC: `ix_order` `rank`), each one's links by `link.seq` (NULL as 0), then target
  id, a target reached twice once, at its first place (`answers-for = LL6136-7`: the list's
  answers in seq order; `answers-for = <term>`: the term's lists in rank order, each list's
  answers in seq order). A row that reads `concept` alone (LOINC `LIST`) lists its selection in
  the order of any other selection (5.6: `rank`), as the oracle's `LIST =` (`ORDER BY
  TargetKey`). The `enumerate` of an implicit value set (4.6) lists the list's targets in
  `link.seq` order, as the oracle's LL value set (cs-loinc.js:2260-2290).
- Every selection is cut to the listed concepts (not unlisted, 5.1).
- Unknown concept x on a `concept` row: empty selection plus the compose note
  `VALUESET_EXPANSION_FILTER_UNKNOWN_CODE`, except where the grammar raises an error (5.5.6).

#### 5.5.4 Literal value case

A filter value matches a stored literal value ignoring case (Unicode simple case folding) when the
row's `value_case` is `any` (the default), and exactly when it is `exact`. Labels (`value_label`)
always match ignoring case.

#### 5.5.5 VCL `of` and set-valued `in`

Offered for a row whose `operators` contain `in` or `of` and whose `reads` is one property code
(link, union, literal, both), `{1}` (the captured property, of those shapes) or `concept`. Nothing
else. A row whose only operator is `of` names no filter (5.5.1) and is not listed in a generated
`CodeSystem.filter` (5.5.7).

#### 5.5.6 Grammar-defined filters and checks

- `cpt`: `modified =` `true` selects no concept and `false` every concept; an expression code is
  in a filtered include only when every filter of the include is `modified = true` (Rust
  `cpt_grammar.rs:23-36`, oracle `cs-cpt.js:513-569`).
- `snomed`: `constraint =` (ECL), `expressions =` (`true`: the include allows expressions); a
  `concept` or attribute value that is not 6-18 digits raises `Invalid concept ID` (422
  `invalid`); an unknown concept on `concept` rows raises `The SNOMED CT Concept {x} is not known`
  for every operator (JS today); `generalizes` follows `compatibility.generalizesLeavesOutFocus`.
- `icd11`: none beyond the expression syntax.

#### 5.5.7 Generated `CodeSystem.filter`

A reader that publishes a CodeSystem resource lists one `filter` per row with `code` (rows with
`code_pattern`, and rows whose only operator is `of`, are not listed): `code`, `description`,
`operator` = `operators` without `of`, `value` = a short text from `allowed_values` or
`"a value"`.

### 5.6 Order

- Expansion: with `order.expansion` `["stored"]`: a whole-system include walks `ix_order` `walk` up
  to `ix.ix_order.walk.reached` (the `active` array for an active-only walk where stored); every
  other selection is listed in `ix_order` `rank` order; a file without a walk lists everything in
  `rank` order. `["id"]`: concept id. `["code"]`: code as binary text. An explicit concept list
  is listed in its written order in every case. With `compatibility.isAListsFocusFirst`, an `is-a`
  or `<<` selection lists its focus concept first, `child-of` lists children in `ix_in` (by
  target) seq order, and `generalizes` (ECL `>`; `>>` adds the focus last) lists the ancestors
  level by level from the focus's parents, each concept's parents in the subsumption property's
  `link` seq order, a concept where it is first reached (cs-snomed.js `filterGeneralizes`). An
  include with several filters is then listed in its first filter's order, the others only
  selecting (expand.js walks the first filter's set and checks the rest): `is-a X` with
  `expressions = false` still lists X first. Without the key several filters are listed in
  `rank` order.
- Text-search ties: `order.searchTies` after the score.
- `$lookup` links and literals: `order.links`, `order.literals` within 5.4.2.
- A server option that ignores these orders (Rust `Parity::expansion_order`, off by default:
  `src/parity.rs`) is outside the format; with it off, Rust's answers differ from the file's
  orders as they do today.

### 5.7 Text search

#### 5.7.1 Language

The search language is the primary subtag of the first requested language (in request order,
`*` skipped) that the code system has names in, or, when `supplementsChooseLanguage` is true, an
applied supplement has; else the primary subtag of `code_system.default_language` when the file
has names in it; else that of the CodeSystem resource's language, else `en`.
`search.names.items.language` fixes the language of the file's own names (RxNorm: `en`); a
supplement's names are searched in the supplement's language. (Rust `catalog.rs:2571-2645`
without the system checks; **not checked** against JS `_sctSearchLanguage`.)

#### 5.7.2 Names, candidates, matching, score

1. Query: cut to 100 UTF-16 units; words by the `text-match/1` tokeniser, deduplicated, at most
   10 non-stop tokens. A one-character token matches only that whole word; a longer one by prefix
   or stem (stemmer of `ix.ix_word.stemmers` for the language; a language whose stemmer the reader
   cannot reproduce is searched without the stored index, over the same names).
2. Names: `search.names` (the selection rules of today's `ix.ix_word.names`; an item without a
   language counts as `code_system.default_language`).
3. Candidates: listed (not unlisted) concepts; with `candidates.active`, active ones only; with
   `candidates.hasLiteral`, only concepts with a literal of `property` whose value is not in
   `except`. The rule applies to name and code hits.
4. Name score: a name scores 0 unless it contains every token; else 90 for an exact name, else
   60/45/30/20 plus up to 10 (`text-match/1`). With `nameScore` `distinct-words` repeated words of
   the name are removed first; `as-written` scores the name as stored. A concept's name score is
   its best name's. Concepts that score 0 are not hits (except the shortlist tail, step 6).
5. Codes: the trimmed query matches a code by `codeMatch`:
   - `text-prefix`: the code starts with the query, compared once as written in upper case and
     once in lower case (ASCII), plus identifiers with `resolves > 0` that start with it;
   - `number-prefix`: the query is 1-18 digits; it matches a code of digits whose integer value is
     in `[q·10^k, (q+1)·10^k)` for some k >= 0 (so leading zeros of the query are ignored and `0`
     matches every code of up to 17 digits).
   `codeHits` `merged`: an exact code scores 100, a prefix 90, combined with the name score by
   maximum. `first`: code hits are listed before every name hit, exact first, then by
   `code-number`.
6. `shortlist` n (one-token queries only): let t be the n-th smallest distinct-word count among the
   candidates; candidates with at most t words are scored (score at least 10); the others are hits
   with score 0, listed after them in tie order. The counts come from the `ix_word` counts row or,
   without a usable stored index, from the same rule applied to the names in memory.
7. Hits: by score descending, then `order.searchTies`.

### 5.8 Expansion limits

- `maxCodes` m: an expansion lists or walks at most m codes of this system (repeats counted); the
  rest are dropped, with warning `VALUESET_EXPANSION_CODESYSTEM_LIMITED`: "Only {m} codes from the
  code system '{system}' can be listed in an expansion (by agreement with its publisher), so this
  expansion doesn't list all the codes asked for" (Rust `expand.rs:4543-4557`).
- `wholeSystem` `refuse`: an `$expand` with a whole-system include of this system is refused, except
  for `count=0` with one include and no exclude (5.8.1).

#### 5.8.1 The refusal

(Superseded: the refusal is the typed 422 `too-costly` issue `CODESYSTEM_TOO_LARGE_TO_ITERATE`, and
`compatibility.wholeSystemRefusalMessage` is gone; a file that has it is refused, see the message
references under section 6.) Formerly: status 500, issue code `exception` (issue type `invalid-data`
as Rust then), text `compatibility.wholeSystemRefusalMessage` with `{system}` substituted, else `The
code system {system} cannot be expanded as a whole`. (Rust
`expand.rs:3036-3055` with the OMOP text `omop.rs:33`, oracle `cs-omop.js:551-559`.) It is checked
after the text-search refusal.

### 5.9 Versions

- A requested version r matches the file's version f when r = f; with `match` `prefix` also when
  r is non-empty and f starts with r (no component boundary: `2.8` matches `2.81`).
- With `partial` s: a request whose version r does not contain s names this file when f starts with
  r + s; among several files the one loaded last wins; such an r is "less detailed" than f. No
  other file has partial versions or a "less detailed" relation.
- Versions of one system are ordered by the oracle's `compareVersionsGeneral` (text comparison).
- `describe` `release-date`: the version is described as `code_system.release_date` written
  `DD-Mon YYYY` (JS `describeVersion` today).

### 5.10 Alternate codes (aliases)

- An identifier with `resolves` 1 or 2 is accepted as a code (unchanged). The reader carries the
  scheme (`property_id`) through resolution.
- `alias_literals` on the scheme row: `{fhir_code: template}`; a concept read through an
  identifier of this scheme reports these property values instead of its stored ones; `{code}` is
  the concept's own code.
- A filter that reads a property named in a scheme's `alias_literals` selects, for a value equal
  to the template's value (with no `{code}`), the scheme's identifiers with `resolves = 2` as codes
  in their own right (NDC `code-type = 11-digit`: the 689,093 11-digit forms; Rust
  `alias_codes.rs` today), in the order Rust lists them today (**not checked**: that order is
  not transcribed here; the JS reader has no implementation to compare).
- `alias_parameter` on the scheme row: `$validate-code` of a canonically written code that is in
  the value set also returns the concept's identifier of this scheme (resolves 1) as an output
  parameter of this name.
- `alias_extension` on the scheme row: a Coding extension of this URL restates the alias form of
  its code; `$validate-code` checks it against the code's identifier of this scheme
  (messages: the grammar's; ICD-11 `_SYSTEM`, `_NOT_ID`, `_NONE`, `_WRONG` as Rust
  `validate.rs:874-915`).

### 5.11 Implicit value sets and maps

- A requested ValueSet URL is answered by the first template of `implicitValueSets` that matches
  (4.6); a `grammar` template hands URLs with `?fhir_vs` on the system URI or an edition URI of the
  file to the grammar (SNOMED CT: `isa/`, `refset`, `refset/`, `ecl/`, the bare form, editions and
  versions, as today).
- `implicitMaps` as 4.7. A map's `$lookup` property is its `mapping` row (4.7), reported by 5.4.

## 6. `compatibility`

Meta `compatibility` is a JSON object. Each member reproduces one upstream provider's answer where
it differs from FHIR or from the other providers; it is no fact about the terminology. Absent
members have the default, which is the plain behaviour of sections 4 and 5. Removing a member
switches the file to the plain behaviour with no other edit, except where the table says a rebuild
follows. A reader that does not implement a member present in a file refuses the file. Unknown
members: refused (a member changes answers, so ignoring one is never safe).

| member | values | default | set in | what happens | copies |
|---|---|---|---|---|---|
| `statusReadingsIgnored` | list, shape of `conceptStatus` | `[]` | LOINC `[{"property":"STATUS","values":{"DEPRECATED":["inactive"]}}]`; OMOP `[{"property":"invalid-reason","values":{"D":["inactive"],"U":["inactive"]}}]` | the listed readings are removed before 5.1 is applied, so `concept.active` (derived) is computed without them | cs-loinc.js `isInactive` = DISCOURAGED only (:372-375); cs-omop.js reports nothing for invalid concepts (:204-217) |
| `generalizesLeavesOutFocus` | bool | false | SNOMED CT true | `generalizes` selects the ancestors without the focus concept | cs-snomed.js:3947 |
| `wholeSystemIncludeActiveOnly` | bool | false | SNOMED CT true | a whole-system include holds active concepts only; a hierarchy walk starts at the active concepts without a parent | cs-snomed.js |
| `isAListsFocusFirst` | bool | false | SNOMED CT true | with `order.expansion` `stored`: an `is-a` / `<<` selection lists its focus first; `child-of` lists in `ix_in` seq order; `generalizes` / `>` ancestors level by level in `link` seq order; several filters in the first one's order (5.6) | cs-snomed.js:908-925 |
| `wholeSystemIncludeEmpty` | bool | false | UNII true | an `$expand` include of the whole system has no codes (expansions only) | cs-unii.js |
| `lookupOmitsTextDefinitions` | bool | false | SNOMED CT true | `$lookup` lists no `definition` (definitions stay designations) | cs-snomed.js:3132 |
| `displayDesignation` | `none`, `once`, `always` | `none` | RxNorm `once`, LOINC `always` (UNII `none`: 7.9) | 5.2.1 step 3 | cs-rxnorm.js:333-336; cs-loinc.js; cs-unii.js |
| `designationUse` | `source`, `none` | `source` | RxNorm, CPT `none` | designations report no use from the item's kind; an item whose kind is not reported is treated as having none (so `preferred = 1` gives `preferredForLanguage`) | cs-rxnorm.js (term type dropped); cs-cpt.js:209-224 |
| `typedDesignationsInLookup` | bool | false | CPT true | when `$lookup` lists designations, it lists each item that has a use once more as a `designation` with parts `code` (the use's code), `value` (the text), `language` (item language, else `en`), in item id order, after the copyright (an expression of the CPT grammar: its focus code's items) | cs-cpt.js:270-300 |
| `lookupListsCopyright` | bool | false | CPT true | `$lookup` lists `code_system.resource.copyright` as a property `copyright` after the designations (an expression of the CPT grammar: once more, as Rust today); a file that sets it without a copyright is refused | cs-cpt.js:252 |
| `lookupNameIsTitle` | bool | false | LOINC, ICD-11 (3), OMOP true | `$lookup` `name` is the title (meta `titles` in the first requested language by primary subtag, else `code_system.title`) instead of `code_system.name` | cs-loinc.js:276, cs-omop.js:158, cs-icd11.js |
| `expansionDeclaresProperties` | bool | true | SNOMED CT, LOINC, RxNorm false | no `expansion.property` declarations (5.4.3) | their providers |
| `expansionKeepsRepeatedDesignations` | bool | false | ICD-11 (3) true | an expansion row keeps a designation that repeats another exactly (the server's dedupe is off for this system) | cs-icd11.js |
| `expansionNeverNests` | bool | false | SNOMED CT, LOINC true | an expansion never nests a row under its parent, whatever `excludeNested` says (the rows are listed flat, as for a system without a hierarchy) | cs-snomed.js and cs-loinc.js do not override `hasParents()` (cs-api.js:448, false), so expand.js:1610-1626 gives their rows no parent |
| `unknownCodeMessageId` | a message reference (below) | absent | UNII `{"id": "UNII_CODE_NOT_FOUND", "params": ["code"]}` | the reason for a code the system does not have | cs-unii.js locate |
| `filterUnknownCodeMessageId` | a message reference | absent | LOINC `FILTER_CODE_NOT_VALID` (code); OMOP `FILTER_CODE_NOT_IN_VALUE_SET` (code) | the reason for a code a value-set filter check cannot locate | cs-loinc.js, cs-omop.js filterLocate |
| `filterRejectMessageId` | a message reference | absent | OMOP `FILTER_CODE_NOT_IN_VALUE_SET` (code) | the reason for a located code a filter clause does not select | cs-omop.js filterCheck |
| `missingValueFiltersAs` | object `{property code: value}` | `{}` | LOINC `{"STATUS": "NotStated"}` | a filter `= value` on that property also selects the concepts with no row of it (`in`: when the list holds the value) | cs-loinc.js:379 |
| `translationDisplayIsSourceDisplay` | bool | false | OMOP true | a translation by `implicitMaps` (4.7) gives each target Coding the display of the concept translated, not the target's own | cs-omop.js `getTranslations` (:713) |

A message reference names a message, never its text (PR #489 `66f6b2b7`): `{"id": <message id>,
"params": [...]}`, the id one of the server's translations (FHIRsmith `translations/Messages.properties`;
this server's table is `src/engine/data/fhirsmith-messages.json`), `params` filling `{0}`, `{1}`, ...
in order, each `code` (the code asked about), `system` (the code system's URI) or `version` (the
file's version). The server gives the message in the request's HTTP languages. A reader refuses a
file naming a message its translations do not have, or a malformed reference. Files written before
messages were named carried the text (`unknownCodeMessage`, `filterUnknownCodeMessage`,
`filterRejectMessage`, `wholeSystemRefusalMessage`); a reader refuses them (re-import, or `tx-import
upgrade`, which replaces each text by the message whose English template reads as it and drops
`wholeSystemRefusalMessage`).
| `lookupRankWhenConceptHas` | list of `{"property", "rank", "when"}` | `[]` | NDC `[{"property":"ndc_exclude_flag","rank":23,"when":"package:ndc_exclude_flag"}]` (the internal literal holding a package's own value; one inherited from the product keeps rank 36) | for a concept with a value of the property `when`, the row `property` takes `rank` instead of its `lookup_rank` | cs-ndc.js extendLookup (a package's FDA rows before its product's) |

Status and rebuild: `statusReadingsIgnored` changes `concept.active`. A file whose member is edited
or removed MUST be rebuilt (section 9.3): `concept.active` recomputed by 5.1, concepts renumbered
active first, every derived table rebuilt. Removing the LOINC member makes 6,018 (2.83) DEPRECATED
concepts inactive and not deprecated (5.1: deprecated needs active); removing the OMOP member makes
23 concepts inactive.

## 7. Per-system content

Each file of a system gets the content below. Values are written by the importer and by
`tx-import upgrade` (section 9). "Rows" lists only non-default columns; every other row of the
catalog keeps the defaults (`fhir_code` NULL, `lookup` `default`, `expansion` `asked`, no ranks,
`internal` 0).

### 7.1 SNOMED CT (all 23 files)

Meta:

```json
"order": {"expansion": ["stored"], "searchTies": ["code-number"],
          "links": ["stored", "property-id", "group", "code"], "literals": ["property", "value"]},
"search": {"names": {"items": {"active": true, "designations": true}}, "candidates": {"active": true},
           "codeMatch": "number-prefix", "codeHits": "first", "nameScore": "as-written",
           "shortlist": 200, "supplementsChooseLanguage": false},
"version": {"match": "prefix", "partial": "/version/"},
"implicitValueSets": [{"grammar": "fhir_vs"}],
"implicitMaps": {"associations": [
   {"relation": "900000000000523009", "equivalence": "inexact",    "relationship": "related-to"},
   {"relation": "900000000000526001", "equivalence": "equivalent", "relationship": "equivalent"},
   {"relation": "900000000000527005", "equivalence": "equal",      "relationship": "equivalent"},
   {"relation": "900000000000530003", "equivalence": "inexact",    "relationship": "related-to"}]},
"grammar": "snomed",
"compatibility": {"generalizesLeavesOutFocus": true, "wholeSystemIncludeActiveOnly": true,
                  "isAListsFocusFirst": true, "lookupOmitsTextDefinitions": true,
                  "expansionDeclaresProperties": false, "expansionNeverNests": true}
```

No `conceptStatus` (`concept.active` is the RF2 flag), no `expansionLimits`. `displayContexts`,
`moduleDependencies`, `edition`, `languages` unchanged. The four association entries are emitted
only for relations the file has (a `record` relation of that code with rows). Not every file has
all four (task 209, query `select p.code from property p where p.shape='record' and p.code in
(<the four>) and exists(select 1 from record r where r.relation_id=p.id)`): sct-intl-20250201 has
all four, sct-test-20250909 only `900000000000526001`, sct-ips-20241216 none (so no
`implicitMaps` key).

`item_use`: `900000000000013009` role `synonym`; `900000000000003001` role `fsn`;
`900000000000550004` no role.

`property` rows:

| code | columns |
|---|---|
| `effectiveTime` | `lookup_rank` 0 |
| `116680003` | `fhir_code` `parent`, `lookup_rank` 1 |
| `child` (inverse of 116680003) | `lookup_rank` 2, `presentation` `{"parts":["description"]}` |
| `moduleId` | `also_asked_as` `["module"]`, `lookup_rank` 3, `presentation` `{"parts":["description"]}` |
| `definitionStatusId` | `fhir_code` `sufficientlyDefined`, `true_value` `900000000000073002`, `lookup` `named`, `lookup_rank` 4 |
| `semanticTag` | `lookup` `named`, `lookup_rank` 5 |
| identifier scheme with `value_system` `http://loinc.org` (sct-loinc, sct-test: `30051010000102`) | `fhir_code` `loinc` |
| records (`shape` `record`) | never reported (5.4.1) |
| `presentation` of the other rows | as today: `116680003` `{"parts":["description"]}`; every other link whose code is an SCTID `{"parts":["description","code-display"]}`; literals and `both` rows whose code is an SCTID `{"parts":["code-display"]}` (cs-snomed.js `extendLookup`: `parent`, `child`, `moduleId` carry no `code-display`, attributes and concrete values do) |
| every other row | defaults |

`filter` rows (13 per file, the same in every file):

| id | code / code_pattern | operators | reads | other |
|---|---|---|---|---|
| 1 | `concept` | `=`, `is-a`, `descendent-of`, `child-of`, `generalizes`, `in`, `is-not-a`, `descendent-leaf` | `concept` | |
| 2 | `code` | the same 8 | `concept` | |
| 3 | `inactive` | `=` | `inactive` | `allowed_values` `["true","false"]` |
| 4 | `display` | `regex` | `designations` | |
| 5 | `moduleId` | `=`, `of` | `moduleId` | |
| 6 | `definitionStatusId` | `=`, `in`, `not-in`, `exists`, `regex` | `definitionStatusId` | |
| 7 | `effectiveTime` | `=`, `in`, `not-in`, `exists`, `regex` | `effectiveTime` | |
| 8 | `constraint` | `=` | `grammar` | |
| 9 | `expressions` | `=` | `grammar` | |
| 10 | pattern `^([0-9]{6,18})$` | `=`, `of` | `{1}` | |
| 11 | pattern `^mapped:([0-9]{6,18})$` | `exists` | `{1}` | |
| 12 | `parent` | `of` | `116680003` | |
| 13 | `child` | `of` | `child` | |

Rows 5, 10, 12 and 13 carry `of` so that VCL `of` and set-valued `in` stay offered where Rust
offers them today (attributes, `moduleId`, `parent`, `child`) while the attribute filters keep
`=` alone (section 11 row 8).

Literal rows of SNOMED CT keep `value_case` `any` (today `value_any_case = 1` on SNOMED literals).

### 7.2 LOINC (2.81, 2.82, 2.83: identical catalogs)

Meta:

```json
"conceptStatus": [{"property": "STATUS", "values": {"DISCOURAGED": ["inactive"], "DEPRECATED": ["inactive", "deprecated"]}}],
"order": {"expansion": ["stored"], "searchTies": ["display", "stored"], "links": ["stored", "property-id", "group", "code"]},
"search": {"names": {"display": "en", "items": {"designations": true, "excludeUses": ["RELATEDNAMES2"]}}},
"version": {"match": "prefix"},
"implicitValueSets": [
  {"url": "http://loinc.org/vs", "include": {},
   "name": "LOINC Value Set - all LOINC codes", "description": "All LOINC codes"},
  {"url": "http://loinc.org/vs/{v}", "v": "^LP", "mustBeCode": true,
   "include": {"filter": [{"property": "ancestor", "op": "=", "value": "{v}"}]},
   "name": "LOINCValueSetFor{v_}", "description": "LOINC value set for code {v}: {display}"},
  {"url": "http://loinc.org/vs/{v}", "v": "^LL", "mustBeCode": true,
   "enumerate": {"property": "LIST", "op": "=", "value": "{v}"},
   "name": "LOINCAnswerList{v_}", "description": "LOINC Answer list for code {v}: {display}"}],
"implicitMaps": {"base": "http://loinc.org/cm/", "maps": [ ...the twelve pairs of today's value, unchanged... ]},
"compatibility": {"statusReadingsIgnored": [{"property": "STATUS", "values": {"DEPRECATED": ["inactive"]}}],
                  "displayDesignation": "always", "lookupNameIsTitle": true,
                  "expansionDeclaresProperties": false, "expansionNeverNests": true,
                  "filterUnknownCodeMessageId": {"id": "FILTER_CODE_NOT_VALID", "params": ["code"]},
                  "missingValueFiltersAs": {"STATUS": "NotStated"}}
```

With the compatibility member, `concept.active` = 0 exactly for DISCOURAGED (2.81: 1,590; 2.82:
1,583; 2.83: 2,224 concepts), as stored today; DEPRECATED concepts (5,966 / 6,001 / 6,018) are
active and deprecated, as both readers report today (Rust by URL at `validate.rs:1551-1559`, JS by
the status text).

`item_use`: `LONG_COMMON_NAME` role `display`, `language_display_rank` 1; `SHORTNAME` role `display`,
`language_display_rank` 2; `DisplayName` `language_display_rank` 3; `LinguisticVariantDisplayName` role `display`;
`RELATEDNAMES2` `as_property` `RELATEDNAMES2`; `ConsumerName`, `PartName` nothing.

`property` rows (codes as in the file; ids 1-57 identical in all three files):

| rows | columns |
|---|---|
| `CLASS`, `COMPONENT`, `PROPERTY`, `TIME_ASPCT`, `SYSTEM`, `SCALE_TYP`, `METHOD_TYP` | `lookup_rank` 0, 10, 20, 30, 40, 50, 60 |
| every other link row with rows or inverse (`Answer`, `AnswerList`, `document-*` 5, `rad-*` 18, `N/A`, `adjustment`, `challenge`, `count`, `analyte-divisor`, `analyte-gene`, `analyte-suffix`, `super-system`, `time-modifier`) | `lookup_rank` 80 |
| `answers-for` | `lookup_rank` 85 |
| `parent`, `child` | `lookup_rank` 90 |
| literals `CLASSTYPE`, `ORDER_OBS`, `EXAMPLE_UNITS`, `EXAMPLE_UCUM_UNITS`, `PanelType`, `AskAtOrderEntry`, `UNITSREQUIRED`, `Copyright`, `ValidHL7AttachmentRequest` | `lookup_rank` 100 |
| `STATUS` (role `status`) | `lookup_rank` 110 |
| new row `RELATEDNAMES2`, shape `item-use`, `fhir_type` `string` (written when the file has the `RELATEDNAMES2` use, which every release has) | `lookup_rank` 120 |
| 12 new rows, shape `mapping`, `fhir_type` `Coding`, codes `loinc`, `ncbi`, `sct`, `hcpcs`, `gene-names`, `rxnorm`, `chebi`, `ncbi-clinvar`, `ncbi-gene`, `ncbi-taxo`, `mdc`, `race` | `lookup_rank` 130, `presentation` `{"parts":["equivalence","version"]}` (cs-loinc.js:465-494: each map value with its version and equivalence) |
| `ancestor` (closure source) | `lookup` `never`, `expansion` `never` |
| `copyright` | `lookup` `never`, `expansion` `never` |
| `Answer\|answers-for` (union) | `internal` 1 |
| `Answer` | `also_asked_as` stays `["answer-list"]` ($lookup only) |

`filter` rows: 61 per file.

- 52 rows, one per link or literal row except `STATUS`, `copyright`, `ancestor`, `answers-for`
  and the union: 43 links (ids 1-31, 42 `Answer`, 44 `child`, 46 `AnswerList`, 48-56) with
  operators `["=","in","regex","exists"]`, `reads` the row, `value_as_display` 1; 9 literals (ids
  32-40) with the same operators, `reads` the row; `CLASSTYPE` also `value_as_display` 1 (its
  `value_label` rows).
- `{"code":"answers-for","operators":["=","in"],"reads":["concept","answers-for"],"then_link":"Answer"}`
  and `{"code":"answers-for","operators":["regex","exists"],"reads":"answers-for","value_as_display":1}`.
- `{"code":"STATUS","operators":["="],"reads":"STATUS","allowed_values":["NotStated","ACTIVE","DEPRECATED","TRIAL","DISCOURAGED","EXAMPLE","PREFERRED","Primary","DocumentOntology","Radiology","NORMATIVE"]}`.
- `{"code":"copyright","operators":["="],"reads":"copyright","allowed_values":["LOINC","3rdParty"]}`.
- `{"code":"ancestor","operators":["=","in"],"reads":"ancestor"}` (`ancestor = X` selects the
  subjects of `ancestor` links to X: the strict descendants).
- `{"code":"concept","operators":["is-a","descendent-of","=","in"],"reads":"concept"}`;
  `{"code":"code","operators":["is-a","descendent-of","="],"reads":"concept"}`.
- `{"code":"LIST","operators":["="],"reads":"concept","then_link":"Answer","allowed_values":"codes"}`.
- `{"code":"answer-list","operators":["="],"reads":"Answer","value_as_display":1}`.

Rust's internal filter `refset` goes: the LL template enumerates `LIST = LL...`, which selects the
same members in the same order (`filters.rs:199-203` treats both alike).

`mapping`: every row whose system is in a map gets `property_id` = that map's row (2.83: 14,863
rows); the rows of systems no map names stay NULL and are not reported, as today (`Unicode` 5,
`CMS LCDS` 1, `http://fdasis.nlm.nih.gov` 728). 2.81 and 2.82 have no mapping rows.

### 7.3 RxNorm (03022026)

Meta:

```json
"conceptStatus": [{"property": "status", "values": {"obsolete": ["inactive"], "archived": ["inactive", "deprecated", "unlisted"]}}],
"order": {"expansion": ["stored"], "searchTies": ["code"], "links": ["property", "code"]},
"search": {"names": {"items": {"designations": true, "language": "en"}},
           "candidates": {"hasLiteral": {"property": "TTY", "except": ["SY"]}}},
"version": {"match": "prefix", "describe": "release-date"},
"compatibility": {"displayDesignation": "once", "designationUse": "none",
                  "expansionDeclaresProperties": false}
```

`status` literal: one row on every concept: `active` (128,902), `obsolete` (99,140), `archived`
(108,388) (section 9). `unlisted` = archived = exactly the concepts with no `SUPPRESS` row today
(query in section 12, R-rxnorm-status), so it replaces `behaviour.domain` and `conceptsWith`.

`item_use`: the 23 term types, no role, no `as_property`, no `language_display_rank`.

`property` rows:

| rows | columns |
|---|---|
| `TTY`, `STY`, `SAB` | `lookup_rank` 0, 1, 2 |
| the 53 relationship link rows (28 with rows, 25 without) | `lookup` `named` |
| unions `RB`, `RO`, `RN` | `lookup` `never`, `expansion` `never` |
| `has_precise_ingredient@RN`, `has_precise_ingredient@RO`, `precise_ingredient_of@RB`, `precise_ingredient_of@RO` | `internal` 1 (still union members); `uri` NULL (today they repeat their relationship's uri, which the 3.1 contract forbids on an internal row) |
| `SUPPRESS` | `lookup` `never`, `expansion` `never` (source material) |
| `status` (role `status`) | `lookup` `never`, `expansion` `never` |

`filter` rows: 61. One per row that is filterable today (59): `TTY`, `STY`, `SAB` with operators
`["=","in"]`, `reads` itself, `code_any_case` 1; the 53 links and 3 unions with operators
`["=","in"]`, `reads` itself, `value_prefix` `"CUI:"`. Plus `{"code":"concept","operators":["=","in"],"reads":"concept"}`
and the same for `code`. A file built with atom relationships (`--atom-relationships`) stores
RXNREL's atom-level rows as identifier statements (value RXAUI1, subject the concept owning
RXAUI2) under internal identifier rows `AUI:<REL>:<RELA>`, with internal unions `AUI:<REL>` and
`AUI:<RELA>` of them (an identifier row with no statements for a name without atom-level rows),
and gives each relationship filter a second row of the same name, value prefix `AUI:`, that reads
`AUI:<name>`: `has_ingredient = AUI:828` selects the concepts owning an atom RXAUI2 of a
`has_ingredient` row whose RXAUI1 is 828.

### 7.4 ICD-11 MMS and ICF

Meta:

```json
"conceptStatus": [{"property": "classKind", "values": {"block": ["notSelectable"], "chapter": ["notSelectable"], "window": ["notSelectable"]}}],
"order": {"searchTies": ["id"], "links": ["property-id", "stored", "code"]},
"search": {"names": {"items": {"designations": true, "includeUses": [null, "indexTerm", "inclusion", "fullySpecifiedName"]}}},
"version": {"match": "prefix"},
"grammar": "icd11",
"compatibility": {"lookupNameIsTitle": true, "expansionKeepsRepeatedDesignations": true}
```

`titles`, `languages` unchanged. The `notSelectable` literal rows are dropped (they equal the
reading exactly: section 12, R-icd11-notselectable).

`item_use`: unchanged rows, no role (see R-roles).

`property` rows:

| code | columns |
|---|---|
| `code` | `lookup_rank` 0, `expansion_rank` 0 |
| `classificationCode` | `lookup_rank` 1, `expansion_rank` 2, `expansion` `always` |
| `classKind` | `lookup_rank` 2, `expansion_rank` 1 |
| `notSelectable` | `shape` `reading`, `fhir_type` `boolean`, uri unchanged, `lookup_rank` 3, `expansion_rank` 3 |
| `blockId`, `codeRange` | `lookup_rank` 4, 5; `expansion` `never` |
| `source` | `shape` `mapping`, `lookup_rank` 6, `expansion` `never` |
| `browserUrl` | `lookup` `named`, `lookup_rank` 7, `expansion` `never` |
| `parent` | `lookup_rank` 8, `expansion` `never` |
| `child` | `lookup` `named`, `lookup_rank` 9, `expansion` `never` |
| `residual` | `lookup` `never`, `expansion` `never` |
| `shortCode` (identifier) | `lookup` `never`, `expansion` `never`, `alias_parameter` `classificationCode`, `alias_extension` `http://id.who.int/icd/schema/extension/classificationCode` |
| `postcoordinationAxis`, `postcoordinationRoot` | records: unchanged |

Uris of `code`, `classKind`, `classificationCode`, `notSelectable` are those of today's
`propertyUris` (already the rows' `uri`).

`filter` rows: `{"code":"concept","operators":["is-a","descendent-of"],"reads":"concept"}`.

### 7.5 ICD-11 Foundation

As 7.4 except: no `conceptStatus` (no `classKind` rows; the oracle forces Foundation selectable,
cs-icd11.js:158-166); no `grammar`; `classificationCode` `expansion` `asked`; `shortCode` has only
`alias_extension` (no `alias_parameter`).

### 7.6 NDC (20261117)

Meta:

```json
"conceptStatus": [{"property": "active", "values": {"false": ["inactive"]}}],
"order": {"expansion": ["stored"], "literals": ["property-id", "stored", "value"]},
"version": {"match": "prefix"},
"compatibility": {"lookupRankWhenConceptHas": [{"property": "ndc_exclude_flag", "rank": 23, "when": "package:ndc_exclude_flag"}]}
```

No `search` (Rust refuses text search on NDC today).

Literals: cs-ndc.js lists a concept's `NDCProperties` rows in rowid order (`ORDER BY IsPackage
DESC, rowid`), so a multi-valued property (`upc`, `nui`, `rxcui`, `pharm_class`, ...) is listed
in source order, not value order (`58151-155`: `upc` `0358151155774, 0358151156771,
0358151158775, 0358151157778`). The importer writes `literal.seq` = the value's place among the
concept's values of that property in that order (0, 1, ...; every row has one) and
`order.literals` `["property-id", "stored", "value"]`. The source repeats a value within one
concept and property 10,464 times, and upstream lists each copy; the copies are kept, and since
the primary key needs them apart, `group_id` counts the copies of one value (0 for the first;
74,758 rows have `group_id` > 0, up to 97). That counter is not a role group: it is the one
remaining use of `group_id` for something else, removable only by putting `seq` in the primary
key (or dropping the copies, an answer change).

`property` rows (`lookup_rank`; every row also `expansion_rank` = its property id, so that `*`
expansions keep today's property-id order):

| rank | codes |
|---|---|
| 1-12 | `code-type`, `synonym`, `description`, `product`, `type`, `active`, `trade-name`, `dose-form`, `route`, `company`, `category`, `generic` |
| 20-22 | `marketing_start_date`, `marketing_end_date`, `sample` |
| 30-47 | `spl_id`, `application_number`, `active_ingredient`, `pharm_class`, `dea_schedule`, `listing_expiration_date`, `ndc_exclude_flag`, `rxcui`, `spl_set_id`, `unii`, `nui`, `upc`, `manufacturer_name`, `is_original_packager`, `pharm_class_epc`, `pharm_class_moa`, `pharm_class_cs`, `pharm_class_pe` |
| | `kind`: `lookup` `never`, `expansion` `never` |
| | `code11` (identifier): `lookup` `never`, `expansion` `never`, `alias_literals` `{"code-type":"11-digit","synonym":"{code}"}` |

`filter` rows:

| code | operators | reads | other |
|---|---|---|---|
| `inactive` | `=` | `inactive` | `allowed_values` `["true","false"]` |
| `kind` | `=` | `kind` | `allowed_values` `["product","package"]`, `value_case` `exact` |
| `category` | `=`, `in` | `category` | `value_case` `exact` |
| `code-type` | `=` | `code-type` | `allowed_values` `["10-digit","11-digit","product"]`, `value_case` `exact` |

`code-type = 11-digit` selects the `code11` identifiers with `resolves = 2` (5.10).

### 7.7 OMOP (20240716 fixture)

Meta:

```json
"conceptStatus": [{"property": "invalid-reason", "values": {"D": ["inactive"], "U": ["inactive"]}}],
"expansionLimits": {"wholeSystem": "refuse"},
"order": {"expansion": ["stored"], "links": ["stored", "property-id", "code"]},
"version": {"match": "prefix"},
"implicitValueSets": [
  {"url": "https://fhir-terminology.ohdsi.org/ValueSet", "name": "OMOPDomain",
   "include": {"filter": [{"property": "domain", "op": "=", "value": ""}]}},
  {"url": "https://fhir-terminology.ohdsi.org/ValueSet/{v}", "name": "OMOPDomain{v}",
   "include": {"filter": [{"property": "domain", "op": "=", "value": "{v}"}]}}],
"implicitMaps": { ...today's value, unchanged, with "used": "to-", and "forwardOnly": true },
"compatibility": {"statusReadingsIgnored": [{"property": "invalid-reason", "values": {"D": ["inactive"], "U": ["inactive"]}}],
                  "lookupNameIsTitle": true,
                  "filterUnknownCodeMessageId": {"id": "FILTER_CODE_NOT_IN_VALUE_SET", "params": ["code"]},
                  "filterRejectMessageId": {"id": "FILTER_CODE_NOT_IN_VALUE_SET", "params": ["code"]},
                  "translationDisplayIsSourceDisplay": true}
```

No `search`. `property` rows: `domain-id` 0, `concept-class-id` 1, `standard-concept` 2,
`vocabulary-id` 3, `concept-class-concept-id` 4, `domain-concept-id` 5, `valid-start-date` 6,
`valid-end-date` 7, `source-concept-code` 8 (`shape` `mapping`), `vocabulary-concept-id` 9,
`invalid-reason` 10 (`lookup_rank`); the 20 relationship links unranked. No row per map key:
OMOP's 78 mapping rows belong to `source-concept-code`, which is how Rust and the oracle report
them (the JS reader's listing under the map keys goes: section 11).

`filter` rows: `{"code":"domain","operators":["="],"reads":"domain-id","where_literal":{"standard-concept":"S"},"value_case":"exact"}`.

Stored order: cs-omop.js lists a `domain` selection from `Concepts` with no `ORDER BY`, so in
`Concepts.rowid` order (`domain = Measurement`: `3003181, 3000483, 4043089, ...`). The importer
writes `ix_order` `rank` and `ids` in that order (`derived-by-importer`); `walk` stays the id
order (a whole-system include is refused anyway).

### 7.8 CPT (2023)

Meta:

```json
"conceptStatus": [{"property": "kind", "values": {"metadata": ["notSelectable"]}}],
"expansionLimits": {"maxCodes": 1000},
"version": {"match": "prefix"},
"grammar": "cpt",
"compatibility": {"designationUse": "none", "typedDesignationsInLookup": true, "lookupListsCopyright": true}
```

No `search`, no `order` (walk = ids). The 2023 release has no `kind` = `metadata` code, so the
reading changes nothing there; it replaces the `notSelectable` literal the importer wrote for such
codes and the reader rule `cpt_grammar.rs:119-120`.

`item_use`: six rows, `system` NULL, `code` = `display` = the designation type: `display`,
`upper`, `med`, `short`, `consumer`, `clinician`; no roles. Every term item (`kind = 0`) gets the
`use_id` of its `designationType` literal (80,527 items); the 11,064 definition items (`kind = 1`)
keep no use. The `designationType` literal rows and property row are dropped.

`property` rows: `kind` `lookup_rank` 0; `modifier` `lookup` `never`, `expansion` `never`.

`filter` rows: `{"code":"kind","operators":["="],"reads":"kind","value_case":"exact"}`;
`{"code":"modifier","operators":["="],"reads":"modifier","allowed_values":["true","false"]}`;
`{"code":"modified","operators":["="],"reads":"grammar","allowed_values":["true","false"]}`.

### 7.9 UNII (2024-06-22)

Meta:

```json
"version": {"match": "prefix"},
"compatibility": {"wholeSystemIncludeEmpty": true,
                  "unknownCodeMessageId": {"id": "UNII_CODE_NOT_FOUND", "params": ["code"]}}
```

No `conceptStatus`, `search`, `order`, `filter` rows, `item_use` rows or `property` rows. Every
name is an item (en, no use, `preferred` 0; 966,646 on 2024-06-22), in the source's `UniiDesc`
order, repeats within a concept dropped; `concept.display` is the first of them. `displayDesignation`
is left at `none`: in upstream's source every `Unii.Display` is NULL (154,561 rows), so cs-unii.js
adds no display designation and its designations are the names alone, none with a use, the first
equal to the display (`$lookup` of R16CO5Y76E: 64 designations). An `$expand` row with
`includeDesignations` leaves that first name out (63), as upstream's does: with no
`preferredForLanguage` designation its preferred designation is the first
(designations.js `preferredDesignation`), which expand.js `#addDetails` does not list
(`t !== pref`); the reader applies this to any row none of whose designations is
`preferredForLanguage` (on the installed files only UNII's).

## 8. Where every existing key and column goes

### 8.1 Meta keys

| today | becomes |
|---|---|
| `behaviour.grammar` | `grammar` |
| `behaviour.filters` | `filter` rows (7) |
| `behaviour.expansionOrder` `ids` / `stored` / `stored-self-first` | `order.expansion` `["id"]` / `["stored"]` / `["stored"]` + `compatibility.isAListsFocusFirst` |
| `behaviour.lookupName` | `compatibility.lookupNameIsTitle` |
| `behaviour.versionAlgorithm`, `behaviour.versionFormat` | `version` (`url` -> `prefix` + `partial`; `natural`, `date` -> `prefix`; `MMDDYYYY` -> `describe` `release-date`) |
| `behaviour.designationUses` | `compatibility.designationUse` |
| `behaviour.distinctDesignationTexts` | `compatibility.displayDesignation` `once` |
| `behaviour.aliases` | `property.alias_parameter`, `alias_extension`, `alias_literals` on the scheme row |
| `behaviour.textSearch` | `search` parameters; `icd11` gone (R-search) |
| `behaviour.preferredForLanguage` | general rule 5.2.1 step 2 |
| `behaviour.expansionLimit` | `expansionLimits.maxCodes` |
| `behaviour.lookupCopyright` | `compatibility.lookupListsCopyright` |
| `behaviour.lookupDesignationCode` | CPT `item_use` rows + `compatibility.typedDesignationsInLookup` |
| `behaviour.lookupOrder` | `property.lookup_rank` + 5.4.2 + `compatibility.lookupRankWhenConceptHas` |
| `behaviour.implicitMaps` | `implicitMaps` (same shape; mapping-shape rows) |
| `behaviour.domain` | `conceptStatus` meaning `unlisted` |
| `behaviour.displayRegex` | SNOMED CT `filter` row `display` reading `designations` |
| `behaviour.generalizesExcludesSelf` | `compatibility.generalizesLeavesOutFocus` |
| `behaviour.wholeActiveOnly` | `compatibility.wholeSystemIncludeActiveOnly` |
| `behaviour.lookupDefinition` | `compatibility.lookupOmitsTextDefinitions` (inverted) |
| `behaviour.keepDuplicateDesignations` | `compatibility.expansionKeepsRepeatedDesignations` |
| `behaviour.plainDesignationIsDisplay` | gone: UNII's items are its designations as stored (`displayDesignation` `none`) |
| `behaviour.wholeSystem` `empty` / `refuse` | `compatibility.wholeSystemIncludeEmpty` / `expansionLimits.wholeSystem` `refuse` |
| `behaviour.unknownCodeVersion` (Rust only, in no file) | gone |
| `behaviour.locateMessage`, `filterLocateMessage`, `filterCheckMessage` | `compatibility.unknownCodeMessageId`, `filterUnknownCodeMessageId`, `filterRejectMessageId` (message references; formerly the text members `unknownCodeMessage`, `filterUnknownCodeMessage`, `filterRejectMessage`) |
| `behaviour.inactiveDesignations` | general rule 5.2.1 (inactive items listed, marked inactive); RxNorm archive atoms stored active |
| `behaviour.displayDesignation` | `compatibility.displayDesignation` (`none` -> `none`, `first` -> `once`, `distinct` -> `always`) |
| `behaviour.displayLanguage` | gone: 5.2.2 |
| `behaviour.deprecatedStatus` | `conceptStatus` meaning `deprecated` |
| `behaviour.declaresProperties` | `compatibility.expansionDeclaresProperties` |
| `behaviour.implicitValueSets` `snomed` / `loinc` / `omop` | `implicitValueSets` templates (SNOMED CT: `{"grammar":"fhir_vs"}`) |
| `linkOrder` `property` / `seq` / `property-seq` / `target-int` | `order.links` `["property-id","group","code"]` / `["stored","property-id","group","code"]` / `["property-id","stored","code"]` / `["code-number","stored","property-id","code"]` |
| `searchTieBreak` `rank` / `display` / `code` / `code-length` | `order.searchTies` `["stored"]` (ICD-11: `["id"]`, no rank array) / `["display","stored"]` / `["code"]` / `["code-number"]` |
| `propertyUris` | `property.uri` + `expansion_rank` + `expansion` (ICD-11) |
| `ix.ix_word.names` | `search.names` (`conceptsWith` -> `unlisted`; `counts` -> `search.shortlist`) |
| `ix.ix_word.format`, `ix.ix_word.stemmers`, `ix.ix_order.*.reached`, `ix.ix_key.*.stats`, `derived-by-importer`, `integrity` | unchanged (derived) |
| `format`, `requires` | unchanged; `requires` gains `fhir-reading` |
| `languages`, `displayContexts`, `moduleDependencies`, `edition`, `titles` | unchanged (release facts; `displayContexts` read by the `snomed` grammar) |

### 8.2 `property` columns

| today | becomes |
|---|---|
| `filterable` | `filter` rows; `ix_set` kind 5 rule (10) |
| `filter_ops` | `filter.operators` |
| `report` NULL / `named` / `always` / `never` | `lookup` `default` + `expansion` `asked` / `lookup` `named` / `expansion` `always` / `lookup` `never` + `expansion` `never` |
| `reported_as` | `fhir_code` |
| `named_links` | gone (no answer on any built file depends on it: section 12, R-named-links) |
| `name_any_case` | `filter.code_any_case` |
| `value_any_case` | `filter.value_case` (`any` default) |
| `default_value` | `compatibility.missingValueFiltersAs` |
| `match_display` | `filter.value_as_display` |
| `selects_members` | `filter.then_link` |
| `also_asked_as`, `true_value`, `value_system`, `uri`, `role`, structural columns | unchanged |
| `presentation` | unchanged, plus the parts `equivalence` and `version` (LOINC's map rows) and SNOMED CT `child`, `moduleId` without `code-display` (7.1) |
| new | `lookup`, `expansion`, `lookup_rank`, `expansion_rank`, `internal`, `alias_*`, shapes `item-use`, `mapping`, `reading` |

### 8.3 `item_use` columns

| today | becomes |
|---|---|
| `reported_as` | `as_property` (+ an `item-use` property row) |
| `role` `fsn`, `synonym`, `name` | `fsn`, `synonym`, `display` |
| new | `language_display_rank` |

### 8.4 Other data

| today | becomes |
|---|---|
| RxNorm `status` literal on inactive concepts only | on every concept (`active`, `obsolete`, `archived`) |
| RxNorm archive atoms `item.active = 0` | `item.active = 1` |
| RxNorm `SUPPRESS` | unchanged, source material, `lookup`/`expansion` `never`, no filter row |
| ICD-11 `notSelectable` literal | dropped; property row becomes shape `reading` |
| CPT item literal `designationType` | `item.use_id` + six `item_use` rows |
| UNII item equal to the display | kept (the first of the concept's names) |
| LOINC `mapping.property_id` NULL | the map key's `mapping` row |
| LOINC `RELATEDNAMES2` use | + `item-use` row |
| ICD-11 `source`, OMOP `source-concept-code` (shape `literal`, no literal rows) | shape `mapping` |
| SNOMED CT LOINC identifier scheme (`reported_as` NULL; name `loinc` in reader code) | `fhir_code` `loinc` |

## 9. Upgrade

`tx-import upgrade SOURCE DEST [-y]` writes a file of this revision from a `tx-terminology/1` file
(`user_version` 1) whose `requires` names `identifier-text` (round 3). Anything older is refused
with a message saying the file is older than the oldest revision the upgrade reads and must be
re-imported (`tx-import convert`); a file of this revision is refused as 9.2 says. The upgrade
tool knows each system's content (section 7) by the served `code_system.uri`, as the importers
do; readers never do. Importers write the same content directly. Every round-3 file has the
tables, columns, identifier types and catalog rows of the round-3 importers, so the upgrade's
only work is the steps below (checked on the 34 files of `editions-t1r2/`: the round-3 importers'
catalog rules, item use roles, catalog rows, resource fields and meta keys change nothing in any
of them).

### 9.1 Steps, in order

1. Copy the fact tables; create `property`, `item_use` and `filter` by section 3; carry every
   unchanged column; map the removed columns by 8.2 (each file: the values of section 7, not a
   mechanical translation where section 7 differs).
2. Data changes (8.4):
   - RxNorm: `INSERT INTO literal (subject_id, property_id, group_id, value, active) SELECT id,
     <status>, 0, 'active', 1 FROM concept WHERE active = 1` (128,902 rows);
     `UPDATE item SET active = 1 WHERE active = 0` (177,997 rows).
   - ICD-11 MMS, ICF: `DELETE FROM literal WHERE property_id = <notSelectable>` (1,547 / 78 rows);
     Foundation has none. The row becomes shape `reading`.
   - CPT: `UPDATE item SET use_id = <use of its designationType value>` for the 80,527 items with
     a `designationType` literal; delete those literal rows and the property row; insert the six
     `item_use` rows.
   - LOINC: insert the `RELATEDNAMES2` and twelve map-key rows; set `mapping.property_id`.
   - ICD-11, OMOP: `source` / `source-concept-code` rows to shape `mapping`.
   - SNOMED CT: `fhir_code` `loinc` on the identifier scheme with `value_system` `http://loinc.org`.
   - Every file: `ALTER TABLE literal ADD COLUMN seq INTEGER` when absent (3.4), every value NULL;
     an NDC file upgraded this way lists multi-valued literals in value order (NULL as 0) until
     re-imported.
3. Meta: delete every `behaviour.*`, `linkOrder`, `searchTieBreak`, `propertyUris`,
   `ix.ix_word.names`; write the keys of section 7; `requires` =
   `["identifier-text","fhir-reading"]`.
4. Recompute `concept.active` by 5.1. On every built file it equals the stored value (section 12,
   R-status); if it does not, renumber (9.3).
5. Rebuild the derived tables: `ix_set` (10), `ix_in`, `ix_by_subject`, `ix_word` from
   `search.names` of the listed concepts (4.4; counts row iff `search.shortlist`; no word index
   without `search`),
   `ix_text_*`; keep the `ix_order` and `ix_key` rows of `derived-by-importer` (remapped if 9.3 ran).
6. Contracts (10), `integrity`, `ANALYZE` without `sqlite_stat4`, `VACUUM`, open by the reader.

### 9.2 Idempotence

Upgrading a file that already requires `fhir-reading` is refused (`<path>: already in the
fhir-reading revision; tx-import rebuild re-derives such a file after an edit`); use the rebuild of
9.3 for content edits.

### 9.3 Rebuild after a status edit

`tx-import rebuild SOURCE DEST` (new): for a file of this revision whose `conceptStatus` or
`compatibility.statusReadingsIgnored` was edited. It recomputes `concept.active` (5.1), orders the
concepts active first keeping their old relative order, rewrites every concept id (`concept.id`,
`item.concept_id`, `link.subject_id`/`target_id`, `literal.subject_id`, `identifier.subject_id`,
`record.subject_id`/`target_id` and node ids in `record.fields`, `mapping.concept_id`,
`property.concept_id`, `node_extra.id`, `ix_key.id`, the `ix_order` arrays), renumbers items above
the new N, updates `code_system.active_count`, and runs 9.1 steps 5-6. `ix_order` arrays written by
an importer keep their order of concepts (ids remapped); a walk restricted to active concepts is
recomputed from the walk.

## 10. Verifier contracts

Kept: every contract of today's README "Contracts" and FORMAT-COMPAT.md "Contracts", except the
two that name `behaviour.expansionOrder` and `ix.ix_word.names`, which become the first two below.
Added:

- any `order` member that uses `stored` for concepts: `ix_order` has `rank` and `ids` (N+1
  entries each);
- `order.literals` uses `stored`: `literal` has the column `seq` (3.4);
- `ix_word` rows exist iff `search` is present; the counts row (`2*(N+1)` bytes) exists iff
  `search.shortlist` is present; every `ix_word` language has a stemmer name;
- `ix_set` kind 5 sets exist only for: the properties a `filter` row reads by code (members of
  a union it reads included; a `{1}` row reads every link, literal, both, union or identifier row
  whose code matches its capture group in full), the literals a `where_literal` names (OMOP
  `standard-concept`: the `domain` filter intersects with it), the properties with
  `refinable = 1`, the properties named by `conceptStatus` (replaces `filterable = 1`), the
  property of `search.candidates.hasLiteral` (the reader's candidate set is the union of its value
  sets), and the hierarchy's subsumption property where a `concept` row offers `child-of` (the
  reader's `child-of` reads its sets). A
  property of the list may have no set: one with no active concept rows, and a closure source
  (`closure_from` of the hierarchy, LOINC `ancestor`), whose links the set builder leaves to the
  descendants sets (kind 4) as today;
- `concept.active` agrees with 5.1 when `conceptStatus` gives any `inactive` meaning;
- an `internal` row has `lookup` and `expansion` `never` and no `uri` (3.1; the writer sets them
  on every row 7 marks internal);
- `requires` = `["identifier-text","fhir-reading"]`; no `behaviour.*`, `linkOrder`,
  `searchTieBreak`, `propertyUris`, `ix.ix_word.names` key; none of the removed columns;
- the column contracts of 3.1, 3.2, 3.3;
- `conceptStatus` names literal rows; every meaning known; `compatibility` members known and
  well-formed (section 6, `expansionNeverNests` included); `lookupListsCopyright` needs
  `code_system.resource.copyright`;
- every `mapping.property_id` that is not NULL names a `mapping`-shape row; every `item-use` row is
  named by one `item_use.as_property`;
- `reading` rows have `code` in (`inactive`, `deprecated`, `notSelectable`) and no fact rows;
- `implicitValueSets` templates are well-formed; a `grammar` template needs meta `grammar`; the
  placeholders of `name`, `title`, `description` are `{v}`, `{v_}`, `{display}`, `{version}` only;
- `implicitMaps` members known (`base`, `maps`, `used`, `forwardOnly`, `associations`),
  `forwardOnly` a boolean;
- `presentation` well-formed (3.1): only `value` and `parts`, known words, `equivalence` and
  `version` only on a `mapping` row;
- the reader's own parse of the meta keys of section 4 and 6 accepts them (Rust
  `edition::reading::Reading::read`);
- the catalog digest of `integrity` lists `filter` after `item_use` (`filter` ORDER BY id).

## 11. Answer changes this revision makes

Every change below is a place where today's readers disagree (one reader moves to the other, or
both to the oracle) or where a quirk goes. Answers not listed stay as today on the `t1r2` files.
"R" = Rust reader, "J" = JS reader, "O" = oracle.

| # | case | today | after |
|---|---|---|---|
| 1 | RxNorm: an SY item whose text equals the display (24 concepts) | R lists it again after the display | dropped (J, O) |
| 2 | UNII `$lookup` designations | R: every item (en, no use); J: display en-US preferredForLanguage, then the others | every item (en, no use), the first equal to the display (R, O) |
| 3 | UNII, CPT, NDC, OMOP text search in J | J searches UNII (and would search the others) | refused 422 `TEXT_SEARCH_NOT_SUPPORTED` (R) |
| 4 | LOINC `$lookup` of an answer list whose `answers-for` seq sorts among its `Answer` seqs (LL6136-7) | R interleaves | Answers in list order, then answers-for (J, O) |
| 5 | LOINC `CLASSTYPE = <label in another case>` | R: nothing | the label's concepts (J, O) |
| 6 | LOINC `child regex`, `AnswerList regex` | R: not understood | evaluated (J, O) |
| 7 | RxNorm filter on an `@` storage row | R: 422 not-supported | `FILTER_NOT_UNDERSTOOD` (J, O) |
| 8 | SNOMED CT attribute filter with an operator other than `=` | R understands | not understood (J, O) |
| 9 | SNOMED CT filter on an unknown SCTID attribute | R error | empty (J, O) |
| 10 | SNOMED CT `module` (alias) and `designation` filters | J accepts | not understood (R, O) |
| 13 | `in` / `not-in` with only empty items | J: empty selection | not understood (R, O) |
| 14 | SNOMED CT text search for a number with leading zeros (`0`, `0101009`) | R: no code hits | numeric-prefix hits (J, O) |
| 17 | SNOMED CT concrete-value properties in `$lookup` | R: by code; J: by property id | by code (R; O not checked) |
| 18 | SNOMED CT LOINC identifier property name (sct-loinc, sct-test) | J: `30051010000102` | `loinc` (R, O) |
| 19 | VCL `of` / set-valued `in` | R offers it on NDC `kind`, `code-type`, ICD-11 `parent`, `child` | only on rows with `in` (5.5.5) |
| 20 | J on ICD-11, NDC, OMOP, CPT, UNII features | J refuses `aliases`, `keepDuplicateDesignations`, `implicitMaps.used`, grammars | J implements this document; refusing a grammar it lacks stays allowed (`icd11`, `cpt`) |
| 21 | OMOP mapping values in `$lookup` | J: under the map keys | under `source-concept-code` (R, O) |
| 22 | display designation language for CPT, NDC, OMOP, UNII in J | `en-US` | `en` (R, O) |
| 23 | UNII whole-system include in `$validate-code` | J: empty | members (R: the setting applies to expansions only; O not checked) |
| 24 | OMOP whole-system `$expand` refusal | J: FilterError (possibly no answer) | 500 with the oracle text (R, O) |
| 25 | OMOP implicit value set `.../ValueSetX...` (no slash after `ValueSet`) | R: domain from the 45th character | no value set |
| 27 | order of RxNorm versions written MMDDYYYY | R: as dates | text (J, O); one installed RxNorm file, no answer differs |
| 28 | literal filter values on NDC, OMOP, CPT | (unchanged: `value_case` `exact` keeps R) | |
| 29 | expansion `status` of a concept whose status literal is `NotStated` | R skips it | reported; no file stores `NotStated` |
| 30 | JS SNOMED CT, LOINC, RxNorm `$lookup` adapters | per-adapter code | the comparator; expected equal except rows 4, 17, 18 (**not checked** by a run) |
| 31 | LOINC and OMOP implicit value sets (`http://loinc.org/vs...`, `.../ValueSet...`) where only a code system resource of the system is installed | R: built from the URL alone | none: the templates are in the edition file (4.6) |
| 32 | `$lookup` link and literal order with R's server option `Parity::expansion_order` off (not the default deployment) | R: property, group, code | the file's `order.links` / `order.literals` whatever the option |
| 33 | VCL `of` / set-valued `in` on LOINC `answers-for` | R offers it | not offered: its `=`/`in` row reads two things (5.5.5) |
| 34 | text search without a usable stored index, names with accented letters | R folds accents for SNOMED CT only | every file's item names (the `text-match/1` tokeniser folds them; answer effect **not checked** beyond the gate) |
| 35 | LOINC filter `refset = <LL code>` in a request | R: the list's answers (as `LIST`) | not understood (J, O): Rust's internal `refset` goes (7.2) |

Kept although the oracle differs (both readers agree today): RxNorm `TTY`/`SAB`/`STY` values match
in any case (O exact); RxNorm `$lookup` lists `STY` for 7,907 archived concepts (O lists nothing);
RxNorm values within one relationship by target code (O by REL first, inferred on 839 concepts);
SNOMED CT
`definitionStatusId`, `effectiveTime` filters (O refuses); `expressions` with any value. O's
`answers-for = <term>` lists the term's lists by its database's key, each in seq order: equal to
the rank order of 5.5.3 for all 676 LOINC 2.83 terms with more than one list (checked against
`Loinc_2.83` and `ix_order` `rank`).

Rows of earlier drafts that the Rust reader does not make, so not changes of this revision (moved
to section 14): SNOMED CT unknown concept with operators other than `in`/`not-in` (R keeps the
compose note), SNOMED CT values that are not 6-18 digits (R keeps an empty selection; O throws
`Invalid concept ID: <value>` inside the filter, cs-snomed.js:3926, 4020, 4064, and how its
expand.js reports that error was not checked), SNOMED CT one-word search without a usable stored
index (R keeps no shortlist), SNOMED CT `$lookup` designations of equal rank (R keeps description
id), "more detailed" versions without `partial` (not traced in R).

## 12. Resolutions

Each open item of the brief, the decision, and the evidence. Code references are Rust `src/` (R),
JS `task204/js/tx/sqlite-v2/` (J) and the oracle `task160/js/tx/` (O) unless a path says otherwise.

**R-requires.** The marker is the feature `fhir-reading` in `requires`; the format label stays.
Both readers refuse an unknown feature (R `edition/file_facts.rs:280-289`; J `meta.js:187-190`) and
already refuse a file lacking a required feature (R `file_facts.rs:295-299`, J `store.js:339-341`),
so the same two tests give both directions. A label `tx-terminology/2` was not chosen: `tx-import
upgrade` and both readers would need a second format path (R `format1.rs:48`, J `store.js:113`)
and the error message would be less specific.

**R-status (LOINC, OMOP, by the owner's later decision).** `conceptStatus` states FHIR's reading;
`compatibility.statusReadingsIgnored` keeps today's answers. LOINC ignores only the `inactive`
reading of `DEPRECATED`, not `deprecated`: both readers report a LOINC DEPRECATED concept as
deprecated today (R `engine/validate.rs:1551-1559` by URL; J workers `validate.js:1349-1356` by the
status text; the oracle's worker compares the same text). Counts (query `select l.value, c.active,
count(*) from concept c left join literal l on l.subject_id = c.id and l.property_id = 41 group by
1,2`): DISCOURAGED is exactly the inactive set in 2.81 (1,590), 2.82 (1,583), 2.83 (2,224);
DEPRECATED, ACTIVE, TRIAL all active. OMOP: all 189 active; invalid-reason D 14, U 9. So
`concept.active` computed by 5.1 equals the stored value on every file.

**R-rxnorm-status.** Query on `rxnorm-03022026.db` (SUPPRESS id 3, status id 65):

| SUPPRESS | status | active | concepts |
|---|---|---|---|
| E or N | none | 1 | 128,902 |
| O | obsolete | 0 | 99,140 |
| none | archived | 0 | 108,388 |

No concept has two values of either. "No SUPPRESS row" = archived exactly, so `unlisted` =
today's `behaviour.domain` complement and `conceptsWith`; `inactive` = `concept.active = 0`
(207,528); `deprecated` on archived gives no output today or after (an inactive concept's status
text wins: R `validate.rs:1543-1560`, J `provider.js:503-509` with workers `expand.js:482-485`).
All 177,997 inactive items belong to archived concepts; no reader reads RxNorm `item.active`
outside `inactiveDesignations` = `plain`, so storing them active changes nothing. The importers
(R `importers/rxnorm.rs:339-345, 384, 733, 1087-1097`; J `import-rxnorm-v2.module.js:106-108,
141, 167-172`) change to write `active` on live concepts and archive atoms with `active = 1`.

**R-icd11-notselectable.** The literal equals the reading in all three files. Query per file:
`select count(*) from concept c where (exists(select 1 from literal l where l.subject_id=c.id and
l.property_id=5 and l.value in ('block','chapter','window'))) <> (exists(select 1 from literal l
where l.subject_id=c.id and l.property_id=6 and l.value in (1,'1','true')))` gives 0 in MMS, ICF and
Foundation; literal rows: MMS 1,547, ICF 78, Foundation 0 (Foundation has no classKind rows). The
oracle's rule ("has a code and classKind category" selectable, `importers/import-icd11.js:484`,
`cs-icd11.js:475`) equals it on this data. The literal is dropped; the property row stays as shape
`reading` to keep its `$lookup` place (rank 3, R `lookup.rs:589-618`) and expansion place
(`propertyUris`).

**R-ndc-active.** Source material. The importers copy column `Active` of FHIRsmith's NDC database
(R `crates/tx-import/src/importers/ndc.rs:191-235, 436, 499`; `tools/convert_ndc_edition.py:73-75,
86, 138`); upstream computes that column from snapshot history not present in the file (O
`importers/import-ndc.module.js:37-39, 918-921`). The reading `{"false": ["inactive"]}` matches
`concept.active` exactly (false 653,541 / true 396,156; no concept without the row).

**R-search.** `names` and `candidates` are data. The other differences are parameters:
`codeMatch` (`number-prefix` for SNOMED CT: J and O match leading zeros by arithmetic, J
`text-index.js:530-545`, while R `edition/search.rs:761-788` does not; disagreement resolved to J),
`codeHits` (R one procedure with scores 101/100 or 100/90; J the same on the files), `nameScore`
(R one call `rank(term, indexed)` at `search.rs:1104`), `shortlist` (R `search.rs:866-912`, J the
same rule). `allWordsInOneName` is not a parameter: a name scores 0 unless it contains every token
in both readers (R `text_search.rs:168-416`, J `tx/library/text-match.js:170-352`). In R the
algorithm name is read in one place (`search.rs:57`); `loinc` changes only a speed path
(`search.rs:1008`), `rxnorm` only the candidates (`search.rs:1124`, `edition.rs:1419-1460`). By
reading, no named `search.algorithm` is needed. The JS reader's four implementations must be
rewritten as this one procedure; its differences from R are rows 13-15 of section 11 and J's
generic search (display-preferred scoring, no aliases), which serves no file once `search` is
absent for CPT, NDC, OMOP, UNII. **Not checked by a run.**

**R-icd11-search.** `icd11` goes. It changes no rule in R (`search.rs:52`, `format1.rs:1588`: only
the registry) and J refuses it (`text-index.js:71-76`). ICD-11 gets the default parameters with its
names selection.

**R-implicit-vs.** Templates for LOINC (`/vs`, `/vs/LP...` as `ancestor =`, `/vs/LL...` as an
enumerated `LIST =`; R `engine/compose.rs:813-1023`, J `provider.js:1637-1669`) and OMOP (R
`edition/omop.rs:27-30`). LOINC LL needs `enumerate` because every reader returns the list as
`include.concept` in list order. SNOMED CT keeps `?fhir_vs` in the grammar (editions, versions,
xsct, `refset` listing, ECL decoding: R `compose.rs:1048-1070`, J `snomed.js:729-792`, O
`cs-snomed.js:4859-5068`); R's extra `list/` form goes with it unless the grammar keeps it (14).

**R-implicit-maps.** `implicitMaps` keeps its shape; maps translate by `mapping.system`, the
`$lookup` property comes from `mapping.property_id` (R already: `format1.rs:1385`,
`facts.rs:2230`; J named them by map key: changes, row 21). SNOMED CT association maps are declared
in `implicitMaps.associations` (relation, R4 equivalence, R5 relationship as R
`catalog/associations.rs:21-24`), the bare `?fhir_cm=<relation>` URL only (J, O; R's
edition-prefixed form goes).

**R-ndc-order.** Packages list FDA rows before the product's (R `lookup.rs:619-703`, O cs-ndc.js).
Only `ndc_exclude_flag` occurs in both groups (on 631,211 packages and 328,067 products; the other
package-only names occur on packages only), and whether a package's value came from its own file
or its product's cannot be told from the file (the source database is not on disk). R places it in
the package group whenever the concept is a package (has a `product` value). So one compatibility
member, `lookupRankWhenConceptHas`, reproduces R exactly; no column is added.

**R-named-links.** Dropped. Only `sct-uk-20261021` sets it, on `1142139005` and `1142140007`;
each has 1 link row, with `active = 0`, and readers read only active links (both:
`facts.rs:1870-1913`, `store.js:921-925`), so no answer depends on it. Both halves of a `both`
property follow its one `lookup` value. (`lookup = named` would be wrong: both readers leave these
links out even when the property is named.)

**R-alias-literals.** Kept as a template on the identifier scheme's row
(`alias_literals`). Storing NDC's 11-digit forms as concepts was rejected: it changes concept
counts, ids, the whole-system listing and `code-type` filtering, all answer changes.

**R-display-rank.** Not specified as the importer's display choice: SNOMED CT's display needs
`item.rank` from language reference sets (`displayContexts`), and LOINC parts, answers and lists
have displays that are no item (6,628 of a 19,789-concept sample match no item). `concept.display`
stays derived by importer procedure. The column the proposal called `display_rank` is not added;
`item_use.language_display_rank` is added with a different, checked meaning: the kinds that give
a display in a requested language (5.2.4), replacing J's hard-coded LOINC list
(`provider.js:476-485`, copied from O `cs-loinc.js:703-716`).

**R-roles.** Role `name` becomes `display`, on the three LOINC uses that have it today
(LONG_COMMON_NAME, SHORTNAME, LinguisticVariantDisplayName; O `cs-loinc.js:1668`); DisplayName gets
none (the proposal's "three including DisplayName" is wrong against the file and the oracle). No
`definition` role: no reader would read it (rule: no written-but-ignored value). ICD-11 gets no
`fsn`: R lists every role's texts as validate alternatives (`validate.rs:1369-1372`), so it would
add 267 MMS texts there.

**R-designations.** The Rust side effect of `preferredForLanguage` (no display designation:
`format1.rs:1453`, `facts.rs:1817-1818`) is reproduced by `displayDesignation` `none` on the files
that set it (ICD-11, NDC, OMOP, CPT, UNII: see R-unii). The `preferredForLanguage` use rule applied
to every file changes nothing for SNOMED CT, LOINC and RxNorm: no item without a use there
(queried on sct-intl-20250201, ips, uk-2023, au; LOINC 2.81-2.83; RxNorm), and RxNorm items all have
`preferred = 0`. Display language: `code_system.default_language` (5.2.2), which is `en-US` for
LOINC and RxNorm (R's `displayLanguage` today), `en` for CPT, NDC, OMOP, UNII and ICD-11 (section
11 rows 2 and 22). No item is consulted: LOINC 2.83 LP7786-9 "CHEM" has a `cs-CZ` PartName equal
to its display, and upstream answers `en-US`.

**R-unii.** Every name stays an item and `displayDesignation` stays `none`. Every concept has
exactly one item equal to its display, always its first (154,561; query
`select count(*) from item i join concept c on c.id = i.concept_id where i.text = c.display`).
An earlier draft dropped that item and set `once`, which put a display designation with
`preferredForLanguage` first; the oracle has none: in its source database every `Unii.Display` is
NULL (154,561 rows), so cs-unii.js `designations()` adds no display entry and lists the `UniiDesc`
names only, none with a use (`$lookup` R16CO5Y76E: 64 designations, the first
`2-(ACETYLOXY)BENZOIC ACID`, equal to the display). UNII has no text search after this revision (R
refuses it today), so the item's words are not needed in an index.

**R-cpt-uses.** The six designation types become `item_use` rows and `item.use_id`;
`designationUse` `none` keeps every designation without a use and the display type's
`preferredForLanguage` (its items have `preferred = 1`: 10,736); `typedDesignationsInLookup`
reproduces `lookupDesignationCode` (R `lookup.rs:408-443`, O `cs-cpt.js:270-300`).

**R-filters.** One `filter` table with the columns of 3.3. Added beyond the proposal, each needed
to keep answers: two rows per code with disjoint operators (LOINC `answers-for`), `reads` as a list
(the LL/answer union), `code_pattern` with a capture (SNOMED CT attribute and `mapped:` families),
`value_prefix` (RxNorm `CUI:`), `allowed_values` `"codes"` (LOINC `LIST`), `value_case` (R obeys
exact case on NDC, OMOP, CPT today, and the oracle is exact for NDC `category` and CPT `kind`;
`any` elsewhere, the JS rule). Generating rules and counts: section 7; R's per-system
`snomed_understands`, `rxnorm_understands`, `loinc_understands` (`edition/filters.rs:369-480`) and
J's dialects (`dialects.js`) go.

**R-orders.** Each `order` member is a list of words, because the current keys are chains
(`property-seq`, `target-int` = number, seq, property, code; LOINC display then rank). `code-number`
is defined as length then text for digit strings: equal to integer order and to today's
`code-length` (SNOMED CT codes reach 18 digits; JS `parseInt` would lose precision). SNOMED CT
needs `links` `stored`, not the default (R orders by `seq`, `facts.rs:1864`; J `snomed.js:259-340`).
OMOP needs `stored` after the number (74 subject/target pairs with two links, 12 in reverse
property order). `literals` is new: R orders SNOMED CT literals by property code, others by
property, group, value (`facts.rs:2006-2025`). ICD-11 `searchTies` `rank` with no `rank` array is
`id`.

**R-expansion-properties.** `propertyUris` becomes row data: `uri` (equal already), `expansion`
`never` on the rows not listed, `expansion_rank` for the `*` order (code, classKind,
classificationCode, notSelectable), which differs from the `$lookup` order. NDC needs
`expansion_rank` = property id because R lists `*` rows in property-id order while its `$lookup`
order is the cs-ndc.js order.

**R-version.** Matching: every value in use acts as a prefix (R `catalog.rs:847-866`, J
`provider.js:123-127` via `version-utilities.js:910-929`); only SNOMED CT resolves partial
versions (`/version/`: R `catalog.rs:1577-1586`, J `provider.js:1615`, O `cs-snomed.js:4826`).
`versionFormat` is replaced by `describe` from `release_date` (equal for RxNorm, both writers derive
it from the version). Ordering follows J and O (row 27).

**R-disagreements.** Every reader disagreement found is in section 11, resolved to the oracle
where it was checked, else to the reader named there.

## 13. Differences from the proposal

- LOINC and OMOP `conceptStatus` and the `statusReadingsIgnored` member (owner's later decision).
- CPT gets `conceptStatus` (`kind` `metadata` -> `notSelectable`), replacing the reader rule.
- ICD-11 Foundation gets no `conceptStatus`.
- Filter columns `values`, `where`, `then` are `allowed_values`, `where_literal`, `then_link`; added
  `code_pattern`, `value_prefix`, `value_case`, list `reads` (R-filters).
- `search` without `allWordsInOneName` (always true), with `nameScore` and
  `supplementsChooseLanguage`; an absent `search` means no text search.
- `version` has `partial` and `describe`; the proposal's `algorithm` is not used (no reader orders
  versions by it). Of round 3's `behaviour.versionAlgorithm` values, the files stated `url`,
  `natural` and `date`, all prefix matches (`match` `prefix`; `url` also `partial`). The Rust
  reader also implemented `semver` (wildcard versions) and `integer` (exact only); no edition file
  states either, so they are dropped: `match` covers `exact` and `prefix`. Code systems loaded as
  FHIR resources keep their own `versionAlgorithm` handling, outside this format.
- `order` members are word lists; `literals` added.
- `item_use.display_rank` replaced by `language_display_rank`; no `definition` role.
- ICD-11 is not "the display with every repeat": R lists no display designation for it today.
- `named_links` is dropped, not folded into `lookup = named`.
- `expansion_rank` and three new property shapes (`item-use`, `mapping`, `reading`).
- SNOMED CT association maps are designed (`implicitMaps.associations`).
- `compatibility.expansionNeverNests` (SNOMED CT, LOINC) replaces the reader's test of the system
  URL for expansions that are never nested; a file without the member nests as before (a native
  edition with a hierarchy nests unless a supplement in force could add one).

## 14. Not settled, not checked

- The draft rows moved out of section 11 (see the paragraph after its table): which answer the
  oracle gives for a SNOMED CT value that is not 6-18 digits (its filter throws
  `Invalid concept ID: <value>`); until checked, readers keep an empty selection.
- `displayDesignation` `none` with a supplement: an expansion row may take a supplement's
  designation as the display (`preferredForLanguage` in the requested language) and leave it out
  of the row's designations, as for any code system; the format does not change that rule. Not
  checked against ICD-11, NDC, OMOP or CPT replays beyond the gate.

- **No run.** Every "keeps answers" statement rests on reading code and on the queries quoted.
  Before the files are installed, both readers must replay their batteries on old and new files
  (`tools/format1_compare.py`, `tools/js_edition_compat.py`) and every difference must be one of
  section 11.
- Remaining per-system code in R that this document does not cover (classified in
  `notes/orders-compat-rust-branches.md`): the SNOMED CT not-found message's module table
  (`engine.rs:45`), the LOINC supplement-designation dedupe (`lookup.rs:363`: read alone, the oracle has it for no provider, cs-api.js `_listSupplementDesignations` lists every supplement designation and drops only a supplement display some designation already has; keyed on the default language it would also drop RxNorm's, whose default language is `en-US`), supplement-only
  filters refused except on SNOMED CT (`selection.rs:867`), MRCM value typing (`facts.rs:2099`), one unknown code in a SNOMED CT `in`
  list failing the filter (`compose.rs:2268`), text search over an explicit concept list
  (`search.rs:71-466`, `edition.rs:1757-1795`). Each must be keyed on the grammar or become data in
  a later revision.
- A value set's `include.concept.display` in `$validate-code`: every native edition answers with
  its own display (in the requested language where the edition has one), not the value set's.
  Run against the oracle on 2026-12-04 with a value set display `my label`: RxNorm 1049502, UNII
  0001H6R5H1, NDC 0002-0013, ICD-11 MMS 1616956984, OMOP 1367571, SNOMED CT 22298006 and LOINC
  8480-6 all return the native display, with or without `displayLanguage` or a `display`
  parameter (validate.js `checkConceptSet` :1923-1924, `pdisp` :1211). R had this for SNOMED CT
  and LOINC only, by system URL; the check is gone. CPT was **not checked** by a run.
- J's RxNorm search keeps score-0 candidates (one-word queries; stop-word tokens); 5.7.2 drops
  them (R). The oracle was not checked.
- J's literal filters accept FHIR search prefixes (`ge5`) on number and dateTime literals; R's
  handling was not checked. Only SNOMED CT `effectiveTime` is affected on the installed files.
- The search language rule (5.7.1) is R's; J's `_sctSearchLanguage` was not compared.
- ICD-11 `child` order: R by concept id, the oracle by `cp.seq`; not checked.
- The order in which `code-type = 11-digit` lists the 11-digit codes.
- `typedDesignationsInLookup` for a CPT expression (focus code's items) is R's behaviour; J has no
  CPT grammar.
- That every SNOMED CT file has all four association relations.
- R's server option `Parity::expansion_order` (off by default) makes R ignore stored orders; the
  format states the order the option's "on" setting gives.
- `display` ordering (LOINC `searchTies`): R uses the ICU root collator (`search.rs:1295`), J
  `localeCompare` without a locale (process-dependent). 4.3 fixes the root collation; J must pass
  an explicit root locale. Whether ICU and V8 agree on every LOINC display was not checked.
