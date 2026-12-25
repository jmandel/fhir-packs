# tx-terminology/1, round 2: review of what was proposed

2026-12-03. Reviews the eight items of task 204 (Rust branch `task204-format1`, JS branch
`sqlite-v2-format-hardening`, upstream draft PR #469, closed by the owner the same day). Neither
branch is merged. The test applied to each item: is it a fact in the file that any reader can act
on, does a new terminology or a new reader work without editing a table of system names, and does
it earn its place.

Verified here: the SQLite affinity behaviour (item 4), the digest timing (item 3), what the
word-index scope selects (item 3b), and the current key table in FORMAT-COMPAT.md. Not verified:
the agent's stemmer counts, and which keys each reader obeys today beyond what FORMAT-COMPAT.md says.

## Verdicts

| # | proposed | verdict | instead |
|---|---|---|---|
| 1a | `requires`: a list of must-understand features; unknown feature refuses the file | keep | |
| 1b | meta is a closed list; any unknown key refuses the file | drop | unknown keys are ignored; known keys are checked strictly |
| 2 | integrity digests, checked by every reader at every open | drop from readers | a `verify` command; facts optional |
| 3a | `ix.ix_word.stemmers`: language -> stemmer name | keep, as an open string | |
| 3b | `ix.ix_word.scope` = `snomed` / `loinc` / `rxnorm` | redo | say which names are indexed, as data |
| 3c | counts row little-endian | keep | |
| 4 | `identifier.value` always TEXT, feature `identifier-text` | keep, simpler | declare the column `TEXT`; readers bind text |
| 5 | contracts written down, builder checks them | keep | |
| 6 | `linkOrder`, `searchTieBreak` removed, decided by system in code | reverse | keep as file data; remove the per-system fallback |
| 7 | drop `n_rows`, `target_kind`, `release_date`, `hierarchy_meaning`, `case_sensitive` | split | drop the two derived ones; keep the three CodeSystem facts |
| 8 | all `behaviour.*` but `grammar` and `filters` retired into per-system tables | reverse | keep as file data; make both readers obey them |
| CPT | `grammar` = `"cpt"`; `filters` may name a grammar-defined filter | keep, `grammar` as an open string | |

## Reasons

**1b. Closed key list.** `requires` already says what a reader must understand. Refusing every
other unknown key on top of that means no informational key can ever be added without breaking
every deployed reader, which is what `requires` exists to avoid. The rule should be the usual
one: a writer that adds something a reader must understand names a feature in `requires`;
anything else unknown is ignored. A known key with a malformed value is still refused. Typos are
caught where they are made: the builder checks what it writes against its own list.

**2. Integrity.** Nothing has gone wrong that this would have caught, and it puts a mandatory
check and two digest definitions (down to SQLite's `quote()` output) into every reader. It also
does not cover the large tables. If wanted, it is a command that checks a file on request
(`tx-import verify`, `node indexes.js --verify`), with the facts optional in meta. The id-range
checks (concepts 1..N, items N+1..N+M) are cheap and are contracts a reader depends on; a reader
may keep those. Measured: the two digests take 1-3 ms on a UK SNOMED CT file, so cost is not the
objection.

**3b. Word-index scope.** `scope` names a system, and the reader switches on it
(`eachSearchName(store, dialect)`): SNOMED CT indexes active designations with a use, LOINC the
display plus items that are not the related-names use, RxNorm items of concepts with a SUPPRESS
literal. Those three selections are data: which rows (concept display, items), which item filter
(active, has a use, excluded use), which concepts (has property P). The index should record its
selection in those terms, one small JSON object, and a reader uses the stored index when the
selection is the one its search wants. A fourth system then needs no new enum value.

**3a. Stemmers.** A name per language is the right shape. It should be an open string: a reader
that cannot reproduce the named stemmer for a language searches without the stored index for
that language. Separately, the two servers should use the same stemmers (Snowball's published
algorithms are the obvious common ground); then the fallback is rare. Per the agent, they differ
today for nl, ru, fr, it, sv, and Rust has none for uk.

**4. Identifier values.** Tested: with the column declared `value TEXT NOT NULL`, SQLite stores
every value as text whatever is bound, and an equality probe matches whether the reader binds
text or an integer. The one form that does not match is integers passed through `json_each`,
which the current JS reader uses for lists, so a feature name in `requires` is still right. The
writer needs no "bind as text" discipline and no contract scan; the schema does it.

**6 and 8. Presentation and order keys.** The proposal replaced file data with tables keyed by
system URL in both servers. That is backwards: a new terminology could no longer say "expand in
stored order" or "`$lookup` reports the title" without code changes in two places, and the two
servers' tables can drift. The argument that every installed file already carries its system's
usual value shows the importers are consistent, not that the keys are redundant.

The real defect is the opposite one, and it is already in FORMAT-COMPAT.md: several keys are
"checked; the server's own rule", and `linkOrder` falls back to built-in per-system rules when
absent. A key that a reader validates and then ignores is the brittle part. The fix:

- each key has one meaning and a default, stated once in the format document;
- both readers obey the file's value, with no per-system override and no per-system fallback
  (absent means the default);
- importers write the value for their system, which is where per-system knowledge belongs;
- a key no reader obeys and no importer needs is removed, one at a time, with the evidence.

Keys to look at individually when doing this: `lookupSkipsMixedLinks` (states a JS provider's
quirk rather than a fact; it may be expressible per property in the catalog), `aliasProperty` /
`aliasExtension` / `aliasLiterals` (three keys for one idea, identifier-aliased codes),
`description` vs `lookupName` (two keys choosing name or title).

**7. Columns.** `n_rows` and `target_kind` are derived and unread: drop. `case_sensitive`,
`hierarchy_meaning` and `release_date` are FHIR CodeSystem facts about the content. Dropping
`case_sensitive` and returning `true` in code would make a case-insensitive system
inexpressible. Keep the three; a reader that does not use one ignores it.

**CPT.** A grammar needs code, so a name in the file that selects an implementation is the
data-driven form (the alternative is matching the system URL). It should be an open string: a
reader refuses a grammar it does not implement, which it must, since it cannot parse the codes.
`behaviour.filters` is plain data. The JS reader should apply the list (refuse a filter not in
it), not refuse the file; that is a few lines.

## What a second attempt would contain

1. `requires` with ignore-unknown, strict known values.
2. Identifier column declared TEXT; feature `identifier-text`.
3. Word index: stemmer names, the selection as data, little-endian counts.
4. Behaviour and order keys kept, each obeyed by both readers, per-system fallbacks removed.
5. `grammar` an open string including `cpt`; `filters` applied by both readers.
6. Contracts written down and checked by the builders; `n_rows`, `target_kind` dropped.
7. Optional: a verify command.

Smaller than the closed PR, and each part can go up on its own.
