# Edition files: the shared format tx-terminology/1

**This server reads only files of the `fhir-reading` revision** (meta `requires` =
`["identifier-text","fhir-reading"]`), specified by [docs/format-round4-spec.md](docs/format-round4-spec.md),
which is normative where it and this page differ. Such a file has no `behaviour.*`, `linkOrder`,
`searchTieBreak`, `propertyUris` or `ix.ix_word.names` key and none of the catalog columns the
spec removes; this page's sections on those keys and columns describe the earlier revision, which
the server refuses (`<path>: a terminology file written before the fhir-reading revision; upgrade
it with tx-import upgrade`). `tx-import upgrade` writes the revision from a file that requires
`identifier-text`; an older file is re-imported.

This server reads one terminology file format, `tx-terminology/1`, the format of the JS engine of FHIRsmith (branch `redesign/405`: `tx/sqlite-v2/README.md` is the format document, `tx/importers/sqlite-v2/schema.sql` the schema; checkout `../.agent-scratch/engine-pr-fixes/cut-spike`). It opens no other database: FHIRsmith's CPT database is converted like the others (`tx-import convert cpt`, [CPT](#cpt) below).

## The rule

One file serves both servers (owner, 2026-11-21). A setting that changes how a system is presented belongs in the file, as a fact both readers obey; per-system knowledge belongs in the importers that write it (review of task 204, `docs/review/format-round2-review.md`). A reader refuses a file that requires a feature it does not know, or states a known key with a value it does not know; it ignores keys it does not know ([Metadata](#metadata)).

A file says what it is before any table is read: meta `format` = `tx-terminology/1` and `PRAGMA user_version` = 1 (`format1::detect`). This server refuses everything else at open:

- a file of the earlier sqlite-v2 schema (user_version 5, `cs_config`, `concept_set`): `<path>: an edition file of the earlier sqlite-v2 schema (user_version 5); this server reads only tx-terminology/1 files: re-import it with the tx-terminology/1 importers`;
- another `tx-terminology/*` version or a wrong user_version: `<path>: a terminology file in format <f> (user_version <n>); this server reads tx-terminology/1 with user_version 1: re-import it`;
- anything else without meta `format` (FHIRsmith's CPT database included): `<path>: not a terminology file (no meta format; user_version <n>); this server reads tx-terminology/1 files: convert a FHIRsmith source database with `tx-import convert <kind> <source> <dest>``.

The manifest refuses `words_sha256` and `ordinals_sha256`: the shared file carries its word index and orders (`ix_word`, `ix_order`). The optional [edition sidecars](README.md#edition-sidecars-optional-unix-off-by-default) are derived by this server in a directory of their own, never written beside an edition, and never an input to the manifest or the shared format.

The catalog logs each opened edition as `Edition <path>: tx-terminology/1 <system>|<version>`.

## The reader

`src/edition/format1.rs` opens a file: format check, the served `code_system` row, meta (`file_facts::FileFacts::read`: `requires`, the known keys' values, the id layout), behaviour settings (`Behaviour::read`, every known key checked), the catalog (`Catalog::load`: `property`, `property_member`). What a property is comes from the catalog: the hierarchy, closure source, inverse rows, unions (RxNorm REL), record relations (SNOMED CT reference sets, language relations, ICD-11 post-coordination), identifier schemes, the ordered list property (LOINC Answer), `refinable` (ECL attributes), `filterable`, `report`. Every statement binds the served `cs_id` (`Edition::sql`).

Point reads bind values as `+?`. On the v0.5 files (sqlite_stat1 only, no sqlite_stat4) dropping it made a SNOMED CT International lookup slower, 86-100 us -> 126-131 us (examples/edition_point_reads, two runs each; membership and subsumption unchanged), so it stays.

## Metadata

The rule for meta keys (`src/edition/file_facts.rs`, `format1::Behaviour::read`):

- meta `requires`: a JSON list of distinct feature names the file's content uses that a reader must understand. A reader refuses a file naming a feature it does not know (`<path>: the file requires the feature <f>, which this server does not know`). Known features: `identifier-text` (below). Writers write `["identifier-text"]`; a file without the key requires nothing.
- A key a reader does not know is ignored, in meta and among `behaviour.*`. A writer that adds something a reader must understand names a feature in `requires`.
- A known key with a malformed value is refused (the message names key and value).
- `provenance.*` is free-form and never read.
- The writer (`tx-import`) checks every key it writes against the format's list (`file_facts::is_known_key`: the keys below, `ix.ix_order.<name>.reached`, `ix.ix_key.<name>.stats`, `provenance.*`) and refuses to finish a file with a key not on it, so a misspelt key is caught where it is written (`writer::check_meta_keys`).

| key | value | default | meaning |
|---|---|---|---|
| `format` | `tx-terminology/1` | (required) | the format |
| `requires` | list of feature names | `[]` | features a reader must understand |
| `languages` | list of language tags | `[]` | every language of the served system's items |
| `displayContexts` | `{relations?, preferred?, use?}` | none (no language relation ranks displays) | the language relations a display is chosen from (SNOMED CT importers write it; every installed SNOMED CT file has it) |
| `moduleDependencies`, `edition`, `titles` | as written by the importers | | release facts |
| `derived-by-importer` | list of `{table: ix_key or ix_order, name}` | `[]` | index rows an index rebuild keeps |
| `linkOrder` | `property`, `seq`, `property-seq`, `target-int` (anything else refused) | `property` | the order of a concept's links (with `fhirsmith_expansion_order`; `property-seq` always) |
| `searchTieBreak` | `rank`, `display`, `code`, `code-length` (anything else refused) | concept id | how text-search hits of equal score are ordered: `rank` stored rank (with `fhirsmith_expansion_order`; without it, `code`); `display` display in the root collation, then stored rank; `code` code as binary text; `code-length` code length, then code. Written: SNOMED CT `code-length`, LOINC `display`, ICD-11 `rank`, every other importer `code` |
| `ix.ix_word.format`, `ix.ix_word.names`, `ix.ix_word.stemmers` | see Word index | | |
| `ix.ix_order.<name>.reached` | integer | | how far a stored order reaches |
| `complete` | `true` (text) | required | Written last. A reader opening a file rejects a missing or different value. |
| `integrity` | `{items, schema, catalog}` | (none) | see Integrity and verify |
| `behaviour.*` | see Behaviour settings | | |

`linkOrder` and `searchTieBreak` are read as the file states them; a file without them has the defaults. There is no fallback by system: the LOINC, ICD-11 and OMOP importers write them (LOINC `seq`; ICD-11 `property-seq` and `rank`; OMOP `target-int`). The installed LOINC and ICD-11 files predate the keys: their answers differ until they are replaced by `tx-import upgrade` output (the report of task 204b lists the differences).

### `identifier-text`

`identifier.value` (and `ix_by_subject.value`) is declared `TEXT NOT NULL`, so SQLite stores every value as text whatever a writer binds; a reader binds identifier probe values as text, lists included (an integer passed through `json_each` would not match a text value; `Edition::identifier_value`). Every file must require `identifier-text`: a file that does not was written before identifier values were TEXT and is refused (upgrade it with `tx-import upgrade`). The name stays in `requires` because it is how a file says it has this layout; a reader that predates the format still refuses it.

## Behaviour settings

meta `behaviour.<key>`, JSON values. Each key has one meaning and a default (absent = the default); this server obeys the file's value, with no per-system override and no per-system fallback; importers (and `tx-import upgrade`) write the value for their system (`<importer>::meta`).

| key | values | default | written for | this server |
|---|---|---|---|---|
| `grammar` | a grammar name (open string), `null` | `null` (plain codes) | SNOMED CT `"snomed"`; ICD-11 MMS and ICF `"icd11"`; CPT `"cpt"` | a registry of grammars by name (`format1::GRAMMARS`: `snomed`, `icd11`, `cpt`); a grammar not in it refuses the file (`codes in grammar X, which this server does not implement`). No grammar by system URL. `snomed` is implemented for `http://snomed.info/sct` only (refused on another system: an implementation limit). `icd11`: postcoordinated expressions (`postcoordination.rs`), open grammar, scale ValueSets (`stored.rs`); `cpt`: codes with `:modifier` codes and the rules that refuse some (`cpt_grammar.rs`), the `modified` filter |
| `filters` | list, `null` | `null` (any filter the catalog supports) | NDC, CPT | the only filters the system understands: `[{"code", "operator": [...], "values"?: [...]}]`; `code` is a catalog property, `inactive`, or a filter the grammar defines (CPT `modified`). Anything else is FILTER_NOT_UNDERSTOOD |
| `expansionOrder` | `"ids"`, `"stored"`, `"stored-self-first"` | `"ids"` | SNOMED CT `"stored-self-first"`; LOINC, RxNorm, NDC `"stored"` | with `fhirsmith_expansion_order`: `stored` walks a whole include from the hierarchy's roots, lists filter selections in `ix_order` rank, and a file without a walk (RxNorm) every selection in rank; `stored-self-first` also lists an is-a root first (`order::js_order`, `Config::self_first`) |
| `lookupName` | `"name"`, `"title"` | `"name"` | LOINC, ICD-11, OMOP `"title"` | `$lookup` name; with meta `titles` the title in the first requested language that has one |
| `versionAlgorithm` | string, `null` | `null` (only the exact version matches) | SNOMED CT `url`; LOINC `natural`; RxNorm, ICD-11, NDC, OMOP, UNII, CPT `date` | a check-system-version criterion matches an edition's version by it (FHIRsmith `versionMatchesByAlgorithm`: `semver` wildcards, `integer` exactly, any other value, `url` and `date` included, a prefix of the version). Absent: only the exact version (no rule by system; no guess from the version string). A code system resource (not an edition) is matched by what it declares |
| `designationUses` | `"keep"`, `"drop"` | `"keep"` | RxNorm `"drop"` | `drop`: a designation reports no use |
| `distinctDesignationTexts` | `true`, `false` | `false` | RxNorm `true` | each designation text once |
| `aliases` | `{parameter?, extension?, literals?}`, `null` | `null` | ICD-11 MMS/ICF `{"parameter":"classificationCode","extension":"…/extension/classificationCode"}`, Foundation `{"extension":…}`; NDC `{"literals":{"code-type":"11-digit","synonym":"{code}"}}` | identifier-aliased codes, one key for three facts: `parameter`, the output parameter `$validate-code` of a canonical code returns its alias under; `extension`, the Coding extension it checks against the alias; `literals`, the values a concept reports when read through an identifier code (`{code}`: its own code). Replaces `aliasProperty`, `aliasExtension`, `aliasLiterals` |
| `textSearch` | `snomed`, `loinc`, `rxnorm`, `icd11` (a registry; another refuses the file), `null` | `null` (the generic search) | SNOMED CT, LOINC, RxNorm, ICD-11 | the text-search algorithm: which names it reads and how it scores them (`search.rs`). The stored word index is used only when `ix.ix_word.names` is the selection that algorithm reads (`file_facts::search_names`) |
| `preferredForLanguage` | `true`, `false` | `false` | ICD-11, NDC, OMOP, UNII, CPT `true` | a designation whose item has `preferred = 1` and no use is reported with use `preferredForLanguage` in its own language |
| `expansionLimit` | integer >= 0 | `0` (no limit) | CPT `1000` | the most codes of this system an expansion lists or walks (FHIRsmith `expandLimitation`; expand.rs `clause_limit`), with the warning naming the limit |
| `lookupCopyright` | `true`, `false` | `false` | CPT `true` | `$lookup` lists `code_system.resource.copyright` as a `copyright` property (once more for an expression of the CPT grammar); a file that sets it without a copyright is refused |
| `lookupDesignationCode` | item literal property code, `null` | `null` | CPT `"designationType"` | `$lookup` (when designations are listed: by default, or `designation` asked for) lists each designation item (`kind = 0` or with a use) that has a literal of this property again, with parts `code` (the literal's value), `value` (the item's text) and `language` (the item's language, else `en`) (an expression of the CPT grammar: its focus code's); a code that is not a literal property of the catalog refuses the file |

`behaviour.description` (name or title as a provider's description) was removed in task 204b: no answer of either server read it. A file that still carries it has an unknown key, ignored.

Round 3 behaviour keys:

| key | values | default | written for | meaning |
|---|---|---|---|---|
| `lookupOrder` | `{"ranks": {name: int}, "concept"?: int, "other": int, "byCode"?: bool}` | none: no reordering | SNOMED CT, RxNorm, OMOP their providers' orders; LOINC (its implicit-map keys at 13, last), ICD-11, NDC, CPT, UNII and the package store the order the reader applied to them | a `$lookup` property's rank: its reported name in `ranks`, else `concept` for a concept-valued one, else `other`; `byCode`: ties by name, then value code |
| `domain` | a property code, `null` | `null` (every concept) | RxNorm `"SUPPRESS"` (the concepts in RXNCONSO; RXNATOMARCHIVE-only concepts are never selected) | the concepts answers select: those with a row of this property (active or not, its `ix_set` kind 6 posting); the file's other concepts stay in the file (history, `$lookup` of a retired code) but no expansion, filter, count, text-search base set or whole-system plan selects them (`Edition::domain_ids`). A code that names no catalog property refuses the file. Replaces the reader's RxNorm live-concept rule |
| `displayRegex` | `"display"`, `"designations"` | `"display"` | SNOMED CT `"designations"` | a `display regex` filter matches any active FSN or synonym in the text-search language |
| `generalizesExcludesSelf` | boolean | `false` | SNOMED CT `true` | `generalizes` leaves out the concept itself |
| `wholeActiveOnly` | boolean | `false` | SNOMED CT `true` | a whole-system selection holds active concepts only; a walk starts at the active concepts without a parent (else at every concept) |
| `lookupDefinition` | boolean | `true` | SNOMED CT `false` | text definitions are the `$lookup` `definition` |
| `keepDuplicateDesignations` | boolean | `false` | ICD-11 `true` | expansion rows keep a designation that repeats another |
| `plainDesignationIsDisplay` | boolean | `false` | UNII `true` | a designation with no use whose text is the display is the display |
| `wholeSystem` | `"list"`, `"empty"`, `"refuse"` | `"list"` | UNII `"empty"`, OMOP `"refuse"` | an include of the whole system |
| `locateMessage`, `filterLocateMessage`, `filterCheckMessage` | string with `{code}`, `null` | `null` | UNII; LOINC, OMOP; OMOP | the provider's reasons: unknown code, code a filter check cannot locate, found code a clause does not select |
| `versionFormat` | `"MMDDYYYY"`, `null` | `null` | RxNorm | versions are dates written MMDDYYYY and sort as dates |
| `inactiveDesignations` | `"omit"`, `"status"`, `"plain"` | `"omit"` | SNOMED CT `"status"`, RxNorm `"plain"` | inactive items as designations: left out; listed with status inactive and checked as retired displays; listed like active ones |
| `displayDesignation` | `"none"`, `"first"`, `"distinct"` | `"first"` | SNOMED CT `"none"`, LOINC `"distinct"` | the display as the first designation: `first` drops a designation of the same text (not use `SY`), `distinct` keeps every one |
| `implicitMaps` | `{"base", "maps": [[system, key], ...], "used"?}` | none | LOINC (`http://loinc.org/cm/`, cs-loinc.js LOINC_MAPS), OMOP (`<system>/ConceptMap/`, `used` `to-`) | the implicit ConceptMaps over `mapping`: map `{base}{key}` to `system`; the keys also name `$lookup` mapping properties. `used` is read by the Rust reader only (the JS reader refuses a file with it) |

A requested version that is an edition URI without its date resolves to the latest edition of it where the edition states `versionAlgorithm` `url` (no rule by system).

Catalog columns of round 3 (`tx-import upgrade` adds them; 0 / NULL: absent): `name_any_case` (a filter may name the property in any case: RxNorm TTY, SAB, STY), `value_any_case` (filter values match stored values in any case: LOINC and RxNorm literals, SNOMED CT literal and both properties), `default_value` (the value of a concept with no row: LOINC STATUS `NotStated`), `match_display` (a link filter value may be the target's display: LOINC links). `behaviour.filters` entries may carry `property` and `where` (OMOP `domain`). `code_system.resource.extension` is listed on the catalog entry (SNOMED CT web-source). LOINC designations carry `item.rank` (its designation order).

Round 3, second pass: `item_use.role` (`fsn`, `synonym`: SNOMED CT description types; `name`: LOINC's display uses), read wherever a reader needs an FSN, a synonym or a display use; `property.selects_members` (LOINC answers-for), `value_system` (SNOMED CT's LOINC scheme), `presentation` (JSON `{value?, parts?}`); behaviour keys `deprecatedStatus` (RxNorm `["archived"]`), `declaresProperties` (SNOMED CT, LOINC, RxNorm `false`), `displayLanguage` (`en-US` for every importer and the package store; default `code_system.default_language`), `implicitValueSets` (`snomed`, `loinc`, `omop`: the URL grammar an edition answers); catalog rows RxNorm `status` (role status, never reported), LOINC `copyright` (`LOINC`/`3rdParty`, `=`, never reported) and a row for every LOINC relationship type. Integer flag columns may be NULL. Meta `propertyUris` (`[[name, uri], ...]`, ICD-11): the only properties an expansion of all properties lists, in that order, with their URIs.

Release facts in meta that change an answer: `titles`, `moduleDependencies` (SNOMED CT), `displayContexts`, `languages`. Per property (catalog): `report`, `filter_ops`, `filterable`. The catalog id and resource name are the `id` and `name` of `code_system.resource`; a manifest `id` or `name` wins. The importers write them (SNOMED CT `x-SCT-<module>-<date>`, `x-xSCT-...` for an xsct edition, none for an undated one, and name `SCT <edition code>` / `SNOMED CT Test Set`; LOINC `x-loinc<version>`; RxNorm `x-RxNorm-<version>`; CPT `x-cpt<version>`); readers have no rule by system for them.

SNOMED CT `semanticTag` (round 3) is a catalog literal (string, not filterable, `report = named`) the importer writes per concept: of its active FSN items (any language) by rank then item id, the first ending in `)` with a `(`, the text between the last `(` and that `)`. No reader derives it; `tx-import upgrade` adds it.

Item uses reported as a property (round 3): `item_use.reported_as` (TEXT): the active items of that use are reported as values of a property of that name (a string; part `language`), not as designations. The LOINC importer sets `RELATEDNAMES2`. A file without the column is refused: `tx-import upgrade` adds it.

Catalog `named_links` (INTEGER, default 0): 1 = the property's links are read only where it is named (a lookup asking for it, a filter, an ECL refinement); the SNOMED CT importer sets it on every `both` attribute. It replaces `behaviour.lookupSkipsMixedLinks`.

### Catalog `report`

`property.report`: `NULL` (listed where a lookup or expansion lists all properties), `named` (`$lookup` lists it when asked for by name or by `*`, not by default), `always` (also on expansion rows), `never` (no lookup or expansion row lists it; filters still read it). `never` replaces this server's per-system lists: RxNorm `SUPPRESS` and its qualified `@` links (which it called hidden: not reported, and not filterable by the catalog's own `filterable = 0`), NDC `kind`, ICD-11 `residual`, CPT `modifier` (filter-only). One value is enough: "hidden" was "never" on a property the catalog already says is not filterable. RxNorm's links listed only when named are `report = named`. Each importer states the rule (`<importer>::report_of`); `tx-import upgrade` applies it to an installed file.

A property's `filter_ops` also decides VCL `of` and set-valued `in`: they are `in` filters, offered on a filterable property whose `filter_ops` allow `in` or are not stated (CPT `kind` and `modifier` state `["="]`).

Names and status (task 204b P9a/P9b): `property.reported_as` (TEXT; NULL: the code) is the name a property is reported and asked for under; `property.also_asked_as` (TEXT, JSON list) further names a request asks for it by, listed under the reported name; `property.true_value` (TEXT) makes it a boolean, true when its value (a link's target code, a literal's value) equals this. `property.role = 'status'` marks the literal holding the concept's status, read with every row and listed by default (at most one; a builder contract). The SNOMED CT importer writes `116680003` -> `parent`; `moduleId` also asked as `module`; `definitionStatusId` -> `sufficientlyDefined`, true for `900000000000073002`, `report = named`. The LOINC importer marks `STATUS` as the status. `property_names.rs` has no per-system name table; the computed `semanticTag` (SNOMED CT) stays code. A file without the columns has no renames: `tx-import upgrade` adds them.

## Word index

`ix_word(lang, word, stem, ids)` (`text-match/1`: words of the `text_search` rules; `ids` a portable Roaring bitmap of concept ids).

- meta `ix.ix_word.names`: which names the index holds, as one JSON object:
  - `display` (language tag, optional): each concept's non-empty `concept.display`, under this tag;
  - `items` (object, optional): items of the served system, filtered by `active` (bool), `designations` (bool: `kind = 0 OR use_id IS NOT NULL`), `excludeUses` (list of `item_use.code`), `conceptsWith` (property code: only concepts with a row of it, in the table its catalog shape says; a code the catalog does not have selects nothing), `includeUses` (list of use codes, `null` for an item without a use: only those; round 3), `language` (tag: every item under it; absent: the item's own language's primary subtag, no language `code_system.default_language`, then `en`);
  - `counts` (bool): the row with word `''` holds per-concept distinct-word counts, an unsigned 16-bit count per concept id 0..N, little-endian (`2*(N+1)` bytes), written and read little-endian on every host.
  The importers state it: SNOMED CT `{"items":{"active":true,"designations":true},"counts":true}`; LOINC `{"display":"en","items":{"excludeUses":["RELATEDNAMES2"]}}`; RxNorm `{"items":{"conceptsWith":"SUPPRESS","language":"en"}}`. The index builder (`writer::build_word_index`) builds from it, with no switch on the system; a file without it gets no word index. A selection with a field the builder does not know is refused.
- meta `ix.ix_word.stemmers`: language -> stemmer name, an open string. This writer: `natural:PorterStemmer` (en: a port of the `natural` package's Porter stemmer), `snowball:<algorithm>` (de, es, fr, it, nl, no/nb/nn, pt, ru, sv), `none` (others).
- The reader uses the stored index only when the file states its selection and stemmers and the selection is the one its text search (`behaviour.textSearch`) reads (`file_facts::search_names`); the search (`search.rs`) is written per system (SNOMED CT, LOINC, RxNorm sources, ranking and dialect SQL), so that table is the one place a system decides which names are read. A selection with a field the reader does not know is malformed: the file is refused (the builder refuses it too). A language whose stemmer is not this server's is searched without the index, that language only.
- A word index without `ix.ix_word.names` or `ix.ix_word.stemmers` is not used: the reader searches without it.

## Contracts

What a reader relies on, checked by the writer before a file is finished (`writer::check_contracts`, before `ANALYZE` and `VACUUM`) and by `tx-import verify`:

- concept ids 1..N (`concept_count`), the active ones 1..A (`active_count`) first; item ids exactly N+1..N+M;
- the `all` and `active` sets (`ix_set` kinds 1 and 2) have N and A members;
- at most one hierarchy (`subsumption = 1`) and one ordered link property;
- `ix_set` keys follow the kinds' conventions; each descendants set holds concept ids 1..N and not its own concept;
- `ix_in` holds exactly the links of the `by_target` properties, `ix_by_subject` exactly the identifiers of the `by_subject` ones;
- a `behaviour.expansionOrder` other than `ids` has `ix_order` `rank` and `ids`;
- stored orders are contiguous blocks of 1,024 little-endian u32s, all full but the last; `rank` and `ids` have N+1 entries, `walk` and `active` at most N; `ix.ix_order.walk.reached` within the walk;
- the word index counts row is `2*(N+1)` bytes, every `ix_word` language has a stemmer name, a word index has its selection;
- the secondary indexes exist (`concept_code`, `item_concept`, `item_external`, `item_definition`, `identifier_code`, `resource_url`, `ix_key_id`, `ix_word_stem`);
- meta: the reader's value checks, every key known, `requires` present;
- after `ANALYZE`: `sqlite_stat1` and no `sqlite_stat4` (checked at finish and by `tx-import verify`).

`property.n_rows` and `property.target_kind` (derived, unread) are no longer written. `code_system.case_sensitive`, `hierarchy_meaning` and `release_date` stay (CodeSystem facts).

At open this reader checks the id layout with a few index probes (`file_facts::check_id_ranges`: min and max concept id 1..N, concept A active and A+1 inactive, the first item id above N): every read by id relies on it. It checks no digest.

## Integrity and verify

meta `integrity` (optional; this writer and `tx-import upgrade` write it at finish, after `ANALYZE` and before `complete`): `{"items": M, "schema": "<sha256>", "catalog": "<sha256>"}`: the number of `item` rows (ids N+1..N+M), and SHA-256 (lower-case hex) of the schema listing (`SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name`, each row `type TAB name TAB tbl_name TAB sql`, NULL sql as empty, joined by LF) and of the catalog listing (`code_system` by `cs_id`, `meta` by key without `provenance.*`, `complete` and `integrity`, `property` by id, `property_member`, `item_use`, `value_label`; each row `table TAB quote(c1),quote(c2),...` in column order, joined by LF) (`file_facts::schema_digest`, `catalog_digest`).

The builder writes `DEST.build` and replaces the destination by rename after finishing, vacuuming and opening the result. Dropping indexes clears both `integrity` and `complete`. A builder can read from its own open connection during construction.

For a current fhir-reading edition predating `complete`, `tx-import upgrade SOURCE DEST` checks the copy against its original integrity facts before adding the marker. Re-import if the file has no integrity facts or fails verification. A marker by itself cannot establish that an interrupted import finished.

`tx-import verify FILE` opens a file read-only, checks the marker and contracts and, when meta `integrity` is present, the file length against its page count, both digests, the item count and ids, and the `all` and `active` sets against the counts; it prints what it checked and exits non-zero naming the failed check. Readers do not check digests.

## Upgrade

`tx-import upgrade SOURCE DEST [-y]` writes a new file from an installed one (the source is only read and copied): `identifier.value` and `ix_by_subject.value` declared TEXT with every value text and `requires` `["identifier-text"]`; `property.n_rows` and `target_kind` dropped; the catalog columns `reported_as`, `also_asked_as`, `true_value`, `named_links` added, and each property's `report`, names, `role` and `named_links` set as its system's importer states them (`importers::system_rules`); the file's own `aliasProperty` / `aliasExtension` / `aliasLiterals` folded into `behaviour.aliases` and `lookupSkipsMixedLinks` into `named_links`; keys the format no longer has removed; a SNOMED CT file's name as the importer writes it; the resource fields and meta keys its system's importer writes that the file lacks (`importers::system_resource`, `importers::system_meta`: `textSearch`, `searchTieBreak`, `versionAlgorithm`, `ix.ix_word.names`, ...); the word index rebuilt from its selection with stemmer names and little-endian counts; then the contracts, `integrity`, `complete`, `VACUUM`, and an open by the reader. Readers have no path for files written before a key existed: such a file is refused or reads as the key's default, and is upgraded.

## CPT

`tx-import convert cpt SOURCE DEST` (`crates/tx-import/src/importers/cpt.rs`) reads FHIRsmith's CPT database read-only (tables `Information`, `Concepts`, `Designations`, `Properties`, each in stored order, the order `tx/cs/cs-cpt.js` loads them in) and writes the file through the shared writer, so indexes, meta, provenance and checks come out as for the other importers. The release is licensed content: the converted file is built locally from a licensed source and never committed; tests convert synthetic databases.

| CPT behaviour (cs-cpt.js) | where the file says it | addition? |
|---|---|---|
| codes, listing order (`conceptList`: table order) | `concept`, ids in source order; `ix_order` `walk` = ids | existing |
| version (`Information.version`), name `CPT`, catalog id | `code_system.version`, `name`; `resource.id` = `x-cpt<version>` | existing |
| every code active, nothing inactive | `concept.active` = 1 | existing |
| display = the code's first designation in source order | `concept.display` | existing |
| designations: English; only type `display` is reported with a use (`preferredForLanguage`) | `item` (kind 0, `en`, source order, no use); `preferred` = 1 for type `display`; `behaviour.preferredForLanguage` = `true` | existing |
| each designation's CPT type (`display`, `upper`, `med`, `short`, `consumer`, `clinician`), which `$lookup` lists | `literal` `designationType` (code, not filterable) on the item | existing (an item literal, as SNOMED CT's `descModuleId`) |
| definition = the display (cs-cpt.js `definition`) | `item` kind 1, `preferred` = 1, the display's text | existing |
| a code of `kind` `metadata` is abstract (`isAbstract`; no 2023 code is one) | boolean literal `notSelectable`, written only when the source has such a code | existing |
| properties (`kind`, and `telemedicine` where a database has it), several values per code in source order | `literal`, string; `group_id` = place among the code's values of that name | existing |
| modifier flag (`Concepts.modifier`), filter `modifier = true/false`, never reported | boolean literal `modifier` on every code (filterable, `=`, `report` = `never`) | `never`: task 204b |
| filters `kind =`, `modifier = true/false`, `modified = true/false`; anything else FILTER_NOT_UNDERSTOOD | `behaviour.filters` | `modified` is not a catalog property: **proposed** (a filter the grammar defines) |
| codes with modifiers (`<code>:<modifier>[:<modifier>...]`), parsed and checked against the provider's rules (`#validateExpression`) | `behaviour.grammar` = `"cpt"`; the rules are the grammar's, in the reader (`src/edition/cpt_grammar.rs`), as in the JS provider | **proposed** value |
| not closed (`isNotClosed`, `filtersNotClosed`: `modified = true` is open) | `code_system.compositional` = 1, and the grammar | existing column |
| `versionAlgorithm` `date` | `behaviour.versionAlgorithm` | existing |

With `grammar` an open string, a reader without the CPT grammar refuses the file by its grammar's name (it cannot parse the codes), and applies `behaviour.filters` (CPT `modified` is a filter the grammar defines).

The smallest honest grammar: the file states that the CPT grammar applies and nothing more. The modifier rules are not facts of the AMA release: FHIRsmith wrote them into its provider (which modifier kinds go with which code kinds, code ranges and lists of base codes for two named modifiers, four sets of mutually exclusive modifiers, the `telemedicine` property for one modifier). A record relation like ICD-11's `postcoordinationAxis` could carry them, but the importer would then hold the same lists, now presented as data of a release that does not contain them. The ICD-11 grammar is different: its axes are in the WHO release.

What is file data for CPT since task 204b (P8): `modifier` has catalog `report` = `never` (filter-only); the AMA notice is `code_system.resource.copyright`, listed by `$lookup` with `behaviour.lookupCopyright`; each designation listed again with its CPT type as `code` is `behaviour.lookupDesignationCode` = `designationType` (the item literal); at most 1,000 codes listed or walked is `behaviour.expansionLimit` = 1000; VCL `of` / set-in are not offered because `kind` and `modifier` have `filter_ops` `["="]`.

What stays this server's own per-system parity code for CPT (FHIRsmith's provider, not the file):

- `$lookup`: an expression lists `modifier` and `modifier-definition` (the grammar's);
- `$expand`: the text filter refused on whole or filtered CPT includes (cs-cpt.js has no search; candidate for a key shared with OMOP, UNII and NDC, which refuse it too).

Plain codes are read by the ordinary fact reader (task 203b); the grammar module makes only the facts its rules read and an expression's own. Against the reader that made CPT facts in code (main 26b03b2) on the earlier conversion, the data-only file gives 0 differences on 4,678 + 4,516 requests with `fhirsmith_expansion_order` on; with it off, 44 `$lookup` answers list a code's two `kind` values in value order instead of source order, the server's own literal order for every edition (as NDC).

The 2023 release (11,064 codes, 88 modifiers, 80,527 designations, 11,078 property values) converts in under 2 s to a 34 MB file. Every table but meta `provenance.builtAt` is the same on each conversion. Against the server at main fc2d187 on the legacy database, 4,678 requests (R4 and R5: $lookup, CodeSystem and ValueSet $validate-code, $expand, $subsumes, CodeSystem search) gave identical answers except one change by meaning: a value set whose CPT filter the provider does not understand is refused at the filter in `ValueSet/$validate-code` (`expression` `ValueSet.compose.include[0].filter[0]`, as validate.js `prepareConceptSet` does with `doesFilter`), where the old reader refused it only when it tested a code it knew, without that path (406 answers), and answered "not in the value set" for a code it did not know (126).

## ICD-11 and NDC

Converters: `tools/convert_icd11_editions.py` and `tools/convert_ndc_edition.py` read FHIRsmith's databases read-only, write the fact tables with final ids through `tools/tx_terminology.py` (catalog computed columns, fact indexes, meta, provenance), then run the JS index builder `tx/importers/sqlite-v2/indexes.js` of the checkout given with `--js` (every `ix_*` table, ANALYZE with sqlite_stat1 only), VACUUM and check the file. Run them with `python3 -I` and `NODE` pointing at Node 24 (the checkout's native modules).

| | ICD-11 | NDC |
|---|---|---|
| alternative codes | short codes as `identifier` (property `shortCode`) `resolves = 1` | 11-digit forms as `identifier` (`code11`) `resolves = 2`; the 120 forms shared by two packages `resolves = 0` on the package that loses |
| definitions | kind 1 items without a use, one per language (not designations) | none |
| post-coordination | relation `postcoordinationAxis` (seq = axis order; fields axis, axisCode, required, allowMultiple, valueSet) and `postcoordinationRoot` (target = root; field axisSeq) | none |
| scale ValueSets | derived from those records (all 23,041 MMS and 2,313 ICF equal the earlier stored copies) | none |
| maps | the Foundation entity as a `mapping` row (property `source`) | none |
| filterable | every literal property | `kind`, `category`, `code-type` |
| orders | `walk` (the linearization) | `walk`, `rank`, `ids` (FHIRsmith's listing); `active` by the index builder |

[docs/icd11-editions.md](docs/icd11-editions.md) has the ICD-11 details.

## The installed files

`../.agent-scratch/fhirsmith-next/editions-t1/` holds every edition of the replay manifest in the new format; `config/replay.t1.local.json` lists them with their digests. The v5 files under `editions/` and elsewhere are untouched.

- Four are the schema spike's v0.5 builds of the same releases, linked: `loinc-2.83`, `rxnorm-03022026`, `sct-intl-20260701`, `sct-uk-20261021` (`../.agent-scratch/schema-spike/v05/editions/`).
- 22 were built with the `redesign/405` importers (`format1/round2/scripts/import.js`, `snomed-v2` from RF2 for International 20250201, US 20240301, 20250301, 20250901 and the Test Edition; `snomed-v2-from-cache` for 15 caches; `loinc-v2-classic` for LOINC 2.81 and 2.82). Each was checked against its v5 file: same system and version, same concept count, same source files by name and SHA-256 (`format1/round2/scripts/check_build.py`). The Australian 2023-07-31 cache fails the importer's display-refset check and was imported with `force` (its v5 file came from an importer without the check). The check, not the cache, is wrong here: `DISPLAY_REFSETS` lists 32570271000036106, GB English and US English for the Australian edition (`sct-v2-common.js`), and the cache importer fails when any listed refset that exists has no members (`import-sct-v2-cache.module.js`), but an Australian release distributes only its own language refset (943,353 rows, one preferred synonym for each of the 662,362 concepts; GB and US English have none). The forced file's display equals the v5 file's on all 662,362 concepts.
- NDC 20261117 and the three ICD-11 2026-01 files come from the converters.
- `cpt-2023-t1.db` is `tx-import convert cpt` of `chaos-data/tc/CodeSystem-cpt-2023.db` (a licensed release: local only).
- `editions-t1/fixtures/` gives the ignored edition tests the file names they ask for.

New bytes written: 19.2 GiB (22 imports 17.7 GiB, NDC 1.2 GiB, ICD-11 0.35 GiB). Not built: the UK Edition 20230412 (`sct-uk-20230412-lo.db`, about 2.5 GiB), which only the ignored test `union_of_native_filter_selections_pages_past_the_materialized_key_ceiling` opens; the disk did not have room for it with 8 GB left free.

## Checks

- `tools/format1_compare.py`: one release in both formats, the v5 binary on the v5 file against this server on the new file, every answer compared, then timed. Batteries for SNOMED CT, LOINC, RxNorm, ICD-11 and NDC.
- The official suites (R4 and R5) with `config/replay.t1.local.json`: per-test results equal the v5 baseline (`runs/coord/official-coord83`).
- `tools/js_edition_compat.py` reads `tx-terminology/1` files (run it with `--js` on the `redesign/405` checkout).

Results on the files above (`../.agent-scratch/fhirsmith-next/format1/round2/`):

| release | requests | identical | warm median, sum over requests, v5 -> new | median per-request ratio | open (median of 20) v5 -> new |
|---|---|---|---|---|---|
| SNOMED CT International 20260701 | 820 | 815 (4 by meaning, above; 1 a port in a URL) | 10,258 -> 7,127 ms | | |
| SNOMED CT UK 20261021 | 2,246 | 2,239 (6 by meaning; 1 port) | 23,425 -> 15,867 ms | | |
| LOINC 2.83 | 832 | 831 (1 port) | 2,919 -> 2,908 ms | | |
| RxNorm 03022026 | 610 | 606 (3 by meaning; 1 port) | 2,386 -> 2,367 ms | | |
| ICD-11 MMS | 975 | 975 | 3,264 -> 3,224 ms | 1.06 | 0.99 -> 4.2 ms |
| ICD-11 ICF | 810 | 810 | 547 -> 607 ms | 1.09 | 0.94 -> 0.63 ms |
| ICD-11 Foundation | 603 | 603 | 2,088 -> 2,051 ms | 1.00 | 0.75 -> 0.49 ms |
| NDC 20261117 | 478 | 478 | 7,016 -> 6,978 ms | 1.02 | 1.34 -> 19.2 ms |

Opening NDC reads every identifier that resolves (689,093) to check that the file does not mix aliases (`resolves = 1`) and codes of their own (`resolves = 2`), which this server does not support in one file; MMS reads its 31,837 maps once for their systems and properties.

Answers that differ from the v5 files of the same release, by the file's meaning: SNOMED CT reference sets whose members are descriptions (`900000000000531004`, `900000000000490003`, UK `1323091000000105`) select the descriptions' concepts in `concept in R` and `^ R`; RxNorm `SUPPRESS` is not filterable (422); an RxNorm RELA the catalog lists with no rows (`has_active_ingredient`) selects nothing (v5: 422).

## Supplement overlays (proposal, task 87; not built)

A design for keeping installed CodeSystem supplements in `tx-terminology/1` files, so that both servers could read one overlay file per supplement and base edition. Nothing here changes the format or the JS engine; it is written for the owner's decision. Measurements: [benchmarks/supplements/RESULTS.md](benchmarks/supplements/RESULTS.md).

### What each server does today

- **This server.** A supplement of 1,024 concepts or more, installed with the manifest, is indexed once into its own SQLite file (`src/layer_store.rs`, layout `v6`, `supplement_index_dir`, named by the SHA-256 of the resource): `facts(ord, code, body)` with each concept as JSON text, and `prop(name, value, ord)`. Keys are codes, so one file serves every edition the supplement applies to. The concept array also stays in memory (the text index of its designations is built from it at start), so the file saves the per-concept fact maps, not the resource. Smaller installed supplements and every request-supplied one are indexed in memory (`Indexed`). Since task 87 a selection that a supplement takes part in resolves the supplement's codes to the edition's local IDs once per supplement and edition file (`Indexed::edition_members`) and combines sets by ID.
- **JS engine (`redesign/405`, `tx/sqlite-v2/layers.js`).** Every supplement in use, installed or supplied, becomes an in-memory database in the base file's own schema: concept rows under the **base** concept IDs, designations as items (IDs above the base's N), properties as literals, `ix_set` kind 5/6 bitmaps, and `all`/`active` as the base's ranges, so that a supplement filter is one more leaf of the base's set algebra. Codes the base does not have are dropped and counted. Layers are kept in a per-process LRU (`supplementLayerCacheMB`, about 120 bytes per concept) keyed by base store, url|version and a content hash, and rebuilt after a restart.

So the JS engine already defines the overlay's content; what it does not do is write it to a file.

### The overlay file

A `tx-terminology/1` file (meta `format`, `user_version` 1) whose served `code_system` row is the supplement (`uri`, `version`, `content = 'supplement'`), bound to one base file:

- meta `overlay.base`: the base file's served `uri|version`, its `concept_count`, `active_count`, and the SHA-256 of the base's `concept(id, code)` rows (not of the whole file, so a re-VACUUMed or re-indexed base still matches). A reader refuses an overlay whose base does not match the file it is laid over.
- meta `overlay.source`: SHA-256 of the supplement resource as installed (the key both servers already use), and the resource itself without concepts in `code_system.resource`.
- `concept`: one row per supplement concept the base has, with the **base's ID and code**; `display` the supplement's display, where it has one. Codes the base does not have (unknown codes; SNOMED CT expressions in `extension-codes` supplements) need a home this format does not have: proposed rows with IDs above the base's last node ID, listed by meta `overlay.foreign` = their count, so that a reader can tell them apart. JS drops them today; this server keeps them (they are answered by code).
- `item`, `item_use`: designations, IDs above the base's last node ID.
- `property`, `literal`: the supplement's properties as literals (`fhir_type` from the supplement's `property.type`), as `fillLayer` writes them.
- `ix_set` kinds 1, 2 (copied ranges of the base), 5 and 6 over base IDs; `ix_word` over the designations (each in its own language), so a text filter on an installed supplement reads postings instead of building a name index at start.
- `node_extra`: concept extensions (`extension-codes` displays, item weights), for round trip.

### What each server would gain

- Both: one build per supplement and base, kept on disk and shared; no index build at start (this server indexed the 500k synthetic supplement into a 188 MB `v6` file and keeps its concepts in memory as well: 1.5 GiB resident and 4 s of start-up for that one supplement); no reading of matching ordinals from a code-keyed table and mapping them to base IDs on each request (`x-review not-in`, 500k on-disk supplement: 170-173 ms here, against 38 ms for the edition's own `not-in` on SNOMED CT; how that time divides was not profiled).
- This server: the `v6` layout, its JSON fact bodies and the in-memory copy of an on-disk supplement's concepts go; supplement facts are read with the same typed readers as the base's; filters become set operations on bitmaps that are already in base IDs.
- JS: installed layers (the Uzbek pack, language packs) survive a restart instead of being rebuilt per process and per endpoint.

### Costs

- One file per supplement **and base edition**. A supplement that applies to many editions (an unversioned SNOMED CT supplement applies to every SNOMED CT file it matches: up to 22 in the replay manifest) needs one overlay each, rebuilt whenever a base is replaced. Today this server's one `v6` file serves them all.
- Format additions both readers must accept and check (`content = 'supplement'` as a served row, meta `overlay.*`, foreign concept IDs): a change to the shared format, so a change on the JS side as well, under the owner's rule.
- A builder in both servers (or one builder the other trusts), and a place for the files, with the same content-addressed naming and lock as today.
- Request-supplied supplements gain nothing from the file: they are built per request (or per upload-cache entry) in memory in either design.

### Recommendation

Do not add an overlay file now. After task 87 this server's selections with a supplement already work in base IDs, so what a shared file would still save is the start-up build and the memory of large installed supplements; the larger part of that (the in-memory copy of an on-disk supplement's concepts, 1.5 GiB for 500k concepts) can be removed inside this server without touching the format, and no supplement in the replay manifest is larger than the 24,650-concept Uzbek pack (a 5.7 MB `v6` file). Against a shared file stand one file per supplement and edition and a change to the shared format on both sides. If large installed packs become common, adopt the JS engine's layer schema as the overlay file as described above (it is the layout JS already builds in memory) and drop `v6` in the same change.
