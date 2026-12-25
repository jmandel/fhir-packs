# tx-terminology/1: clarity review and proposed round 4

2026-12-04. Three independent reviews of the format as it stands on Rust main (`3642a6d`) and the JS
branch `sqlite-v2-format-round2` (`be5ca218`): a naive-reader test, a hidden-mechanism audit, and a
cross-terminology consistency review. Their full reports are in `format-clarity/`. This page is the
coordinator's consolidation. "Checked" below means the coordinator re-ran the query or read the code.

## What is wrong

Rounds 2 and 3 turned per-system `if` statements into keys one at a time. The result is data, but
much of it is a renamed `if`: a switch named after where one provider's habit shows up, not a fact
about the terminology. So one idea has several spellings, some keys work by proxy, some are obeyed
by one reader only, and a good deal of per-system code is still there.

Checked:

- **Proxy.** RxNorm `behaviour.domain = "SUPPRESS"` and `ix.ix_word.names.conceptsWith = "SUPPRESS"`
  mean "concepts in the current release", through a property that happens to be on all of them.
- **Wrong data.** Six files (CPT, NDC, UNII, three ICD-11) carry LOINC's `behaviour.lookupOrder`
  (`CLASS`, `COMPONENT`, ...). The real ICD-11 and NDC order is hard-coded by system URI in
  `src/engine/lookup.rs:589,618`.
- **Per-system code still in the Rust server.** About 130 lines that compare or match on a system
  across 23 non-test files (`edition/facts.rs` 26, `catalog.rs` 21, `catalog/selection.rs` 17,
  `engine/compose.rs` 12, `engine/validate.rs` 8, ...). The "146 to 47" figure reported after round
  3 counted only the rows of that round's sweep and was wrong as a statement about the server.
- **A fallback by coincidence.** A file without `behaviour.filters` gets LOINC's filter vocabulary in
  Rust unless it is SNOMED CT or RxNorm (`src/edition.rs:1339-1343`).
- **Status by URL.** LOINC `DEPRECATED` is reported deprecated by a check of the system URL
  (`src/engine/validate.rs:1555`), while the file says `deprecatedStatus = []`.

Reported by the reviewers with file:line, not re-checked by the coordinator:

- `versionAlgorithm` values `url`, `natural` and `date` all behave as a prefix match; `url` is not a
  FHIR code.
- `preferredForLanguage` has a second, undocumented effect in Rust (turns off the display-as-
  designation step); UNII sets it with no preferred items, so only the side effect applies.
- `displayDesignation = "distinct"` keeps every designation, equal texts included.
- `textSearch = "rxnorm"` hides rules in both readers (only current concepts, not term type `SY`).
- JS ignores `value_any_case`, `selects_members`, and `linkOrder` for LOINC and RxNorm; Rust never
  reads `declaresProperties` or `deprecatedStatus`.
- 18 of 33 behaviour keys are set by exactly one system. Nine keys govern designations. Four order
  keys have four shapes. "Which concepts answers select" is said in six places.
- LOINC DEPRECATED concepts are stored active and DISCOURAGED ones inactive; nothing in the file
  says so. OMOP deleted concepts are stored active.

## Rules for round 4

1. A fact is stored on the thing it is about: a concept column, a catalog row, a use row, a status
   value. A global switch is the last resort.
2. A name says the meaning, in FHIR's word where FHIR has one (`inactive`, `deprecated`,
   `notSelectable`, `CodeSystem.filter`, `designation.use`, `versionAlgorithm`).
3. No proxies. If the importer knows a fact, it writes that fact.
4. One shape per idea, one word list shared by every key of a kind.
5. The default is plain FHIR behaviour. A key exists only if an eleventh terminology could
   sensibly set it.
6. An old provider's habit is not a format fact. Either every system gets the behaviour, or it is
   stated as content, or it goes.
7. Every reader obeys every key it accepts, or refuses the file. No "written but ignored".
8. A reader has no table, fallback or branch by system. What needs an algorithm is named in the
   file, and the name hides no data.

## Proposed shape

Superseded on 2026-12-04 by `format-round4-proposal.md` (the same text as
`tx/sqlite-v2/PROPOSAL-fhir-reading.md` on the JS branch, commit `5dff8215`, draft PR
jmandel/FHIRsmith#7). The earlier table here proposed per-concept `listed` and `not_selectable`
columns; the owner rejected those: tables hold source material, and a meta mapping
(`conceptStatus`) gives each source value its FHIR meaning.

## Decision for the owner

Rule 6 conflicts with the match-JS policy in a handful of places. Some keys exist only to reproduce
an upstream provider's answer where it differs from FHIR or from the other providers:
`generalizes` leaving out the concept itself (SNOMED CT), which repeated designation texts are
dropped, the three unknown-code message texts, `declaresProperties`. Options:

- **(a) One behaviour for every system**, FHIR's where FHIR defines it. Fewer keys; a known list of
  answer differences against upstream's providers.
- **(b) Keep upstream's answers**, stated as honestly named content-level data where possible, and
  as a small clearly labelled `compatibility` section where not.

Recommendation: (b) for now, with the compatibility keys in one labelled group so that nobody
mistakes them for facts about a terminology, and each one listed with the upstream behaviour it
copies so it can be deleted when upstream changes.

## Not verified

Whether one parameterised search reproduces the four current rankings; the answer changes of each
removal; the designation-rule merge (needs a code read of every path first).
