# SNOMED CT English dialect designations (task 85A)

Behaviours A, B and C of [status-85-label-changes.md](status-85-label-changes.md): how FHIRsmith main chooses and
tags English SNOMED CT designations, whether that is right against the edition data, and what this server does.

Sources (read only):

- FHIRsmith main: `tx/cs/cs-snomed.js` in `../.agent-scratch/engine-pr-fixes/cut-spike` (branch `fix/405-au-loinc`,
  `b0cea4fa`). The file is byte-identical to `origin/main` (`fba0dcd3`) apart from one added export; the dialect rule
  is main's `681109ee` ("choose the display by English dialect") plus `12de6896` (the national English reference
  sets). `tx/library/designations.js` and `tx/workers/validate.js` are identical to `origin/main`.
- The JS engine the replay oracle runs on those files: `tx/sqlite-v2/snomed.js` (same checkout), which ports the rule
  and reads the order from the file.
- Edition files: `../.agent-scratch/fhirsmith-next/editions-t1/*.db`, queried with `sqlite3 -readonly`
  (`task85a/scripts/acc.sh FILE CODE` lists a concept's descriptions with their language reference set acceptability).
- Replay bodies: `runs/status-85/js-r4` (JS), `task86/replay/main` (this server, `main`), `task86/replay/85a-final`
  (this branch).

## Upstream rule

### Display reference sets per edition

`cs-snomed.js` `_displayRefsetOrder()` (lines 510-536) is a table by edition module:

| Edition | Order |
|---|---|
| International 900000000000207008, test edition 31000003106, US 731000124108 and 5991000124107 | US |
| UK 83821000000107, UK Clinical 999000021000000109 | GB |
| Australia 32506021000036107 | AU, GB, US |
| Canada 20621000087109 | CA, US, GB |
| New Zealand 21000210109 | NZ, GB, US |
| Ireland 11000220105 | IE, GB, US |
| any other edition (Swiss, Danish, Belgian, Dutch, Swedish, Spanish, IPS, LOINC extension) | US, GB |

The redesign/405 importers write the same table into each file as meta `displayContexts.relations`
(`tx/importers/sct-v2-common.js` `DISPLAY_REFSETS`, `setMeta('displayContexts', ...)`); the JS engine reads the
order from there (`tx/sqlite-v2/store.js` line 390, `this.displayRefsets`), not from a table. In the installed files
the Swiss, Danish, Belgian, Dutch, Swedish, Spanish, IPS and LOINC-extension files say `[US, GB]`, International, US
and the test edition `[US]`, UK `[GB]`, Australia `[AU, GB, US]`. The same order also derives `item.rank` (0: a
synonym preferred in one of these sets, 1: preferred in another language set, 2: the rest) and `concept.display`
(the synonym preferred in the first set that has one).

### Dialect tags

`LANGUAGE_REFSET_DIALECTS` (lines 84-89): the English ECL dialect aliases read as refset to tag: US 900000000000509007
`en-US`, GB 900000000000508004 `en-GB`, AU `en-AU`, CA `en-CA`, NZ `en-NZ`, IE `en-IE`. `_preferredDialects()`
(575-584) gives the tags whose reference set marks a description Preferred; `_displayRefsetRank()` (588-597) the
position of the first display reference set that does.

### Expansion designations (`designations(..., significantOnly = true)`, lines 3157-3225)

The first FSN of each language; per language the preferred synonym with the lowest display reference set rank (the
first in release order among equals); then, for each dialect tag, the first synonym that dialect prefers, under the
tag, where it is not the term that stands for its language. The display is added as a separate designation tagged
with the dialect of the set that chose it (`getDisplayNameEx`, 631-693) and is not listed. The port
(`sqlite-v2/snomed.js` `_designations`, lines 151-246) does the same.

Danish edition, 42665001: `Nursing home (environment)` (en, FSN), `Long term care facility` (en),
`Nursing home` (en-GB).

### Lookup and validate-code designations (the non-significant branch, lines 3226-3284)

Every description, sorted (stable) by: synonyms preferred in a display reference set, in the order of the sets; then
synonyms preferred in another language set; then the rest. The first preferred synonym of a language keeps the bare
language; a later one gets the first dialect that prefers it and the first does not. So in a `[US, GB]` edition the
US term is `en` and the GB term `en-GB`; in the UK edition `[GB]` the GB term is `en` and the US term (the 2026 UK
file carries the US set too) is `en-US`.

### Display by request language

- none: `concept.display`, the first display set's term (Swiss 732978007: `Ampule`).
- `en`: the same. `Designations.preferredDesignation` takes the first English synonym, which is the first display
  set's term because of the order above.
- `en-US`: the display designation is tagged `en-US` when the US set chose it, so `Ampule`.
- `en-GB`: the designation tagged `en-GB`, `Ampoule`.
- A national edition without its own English set (Swiss, Danish, Dutch...): US then GB, as the table says.

## Behaviour A: designations in expansions and validate-code messages

### What changed in the replay

Ten `$expand` calls (dk core #28, #33, #39, #42, #44, #580, #584, #590, #592, #598) list the US synonym as `en` and
add the GB one as `en-GB`; three `$batch-validate-code` messages (dk core #89, #91; iknl #22) tag the GB term
`(en-GB)` in the list of valid displays.

### Judged against the data

In the Danish and Swiss files both terms are preferred synonyms of language `en`, one in the US set and one in the GB
set (for example 42665001: `Nursing home` is GB Preferred and US Acceptable, `Long term care facility` the reverse);
the edition has no English set of its own. Before this branch this server took, for plain `en` in an expansion, the
first preferred synonym in release order. That is an arbitrary mix: in the Swiss 20260607 file 36,694 concepts have
different US and GB preferred terms, and in 15,720 of them the GB description comes first in release order, so an
expansion listed the GB term as `en` for those and the US term for the other 20,974, next to a `display` that is
always the US term. It contradicted this server's own rule (task 32, `7a384c5`: plain `en` is the edition's display)
and did not offer the GB term at all.

Upstream's result is consistent with the data: the term the first display set prefers is the edition's English term
and equals `display`; the other dialect's term is listed and labelled with the dialect whose set prefers it.

### Is `en` (untagged) right for the US term?

Yes, defensibly. RF2 descriptions carry the language code `en` only; the dialect comes from the language reference
set. The term that stands for the language in this edition is reported as the language, the other dialect is marked
as the exception. Tagging the edition term `en-US` as well would leave no plain `en` designation, would make the
International and test-edition expansions differ from the published tx-ecosystem expectations (for example
`sct/expand-inactive-response.json` lists the synonyms as `en`), and would change every SNOMED CT expansion in
every edition. Requests for `en-US` still get the US term (the display designation, and `_dialectDisplay` here).

### The count in the message ("one of 2 choices:" followed by three)

An upstream bug, not specific to SNOMED CT. `validate.js` builds the message with
`dc = list.displayCount(workingLanguages, null, true)` (lines 1351 and 1641) and lists
`list.present(workingLanguages, defLang, true)`. `designations.js` `displayCount()` (443-482) counts in tiers and
stops at the first that matches anything: a FULL match of the tag first (`en` against `en` matches, `en` against
`en-GB` does not), then language-region, then language. `present()` (487-525) lists every designation whose
language matches at the LANGUAGE level, `en-GB` included. Once a designation is tagged `en-GB`, the count is short by
the number of such designations. Measured: in all three replay calls the JS messages differ from this branch's only
in the count, and always by the number of `(en-GB)` entries (dk core #91: "one of 5 choices" before six displays).

Repro request for upstream (not posted):

- Server: FHIRsmith main with the Danish edition 20250930 (any edition whose display sets are US then GB), or the
  International edition (US only: `Nursing home` is then the second English preferred synonym and is tagged en-GB).
- Request: `POST /r4/CodeSystem/$validate-code` with `system=http://snomed.info/sct`, `code=42665001`,
  `display=plejehjem`, `displayLanguage=en`, `lenient-display-validation=true`.
- Expected: "Valid display is one of 5 choices: 'Long term care facility' (en), 'Nursing home' (en-GB), 'Nursing home,
  NOS' (en), 'NH - Nursing home' (en) or 'Nursing home (environment)' (en)".
- Actual (dk core #89 in the replay, `runs/status-85/js-r4` call 872): "one of 4 choices:" with the same five.
- Cause: `displayCount()` and `present()` use different language matching. The count should be the number listed
  (count the same designations `present()` lists).

Verified on the Danish edition through the replay; the International-edition form is inferred from the same code
path, not run.

### Verdict

- Designation choice, order and tags: MATCH (implemented).
- Count in the message: UPSTREAM WRONG. This server keeps the count equal to the number listed; dk core #89, #91 and
  iknl #22 stay different from JS by the count only, an expected difference.

## Behaviour B: ch-core #88, 732978007 in the Swiss edition with `displayLanguage=en`

### Upstream

`Ampule` (US): the Swiss edition has no table entry, so `[US, GB]`.

### Judged against the data

The Swiss file's language reference sets are Swiss French 2021000195106, Swiss Italian 2031000195108, Swiss German
2041000195100, GB English and US English; no Swiss English set, and 42 English descriptions in the Swiss namespace.
For 732978007, `Ampule` is US Preferred, `Ampoule` GB Preferred, the FSN `Ampule (unit of presentation)` Preferred in
both. Nothing in the edition prefers a dialect for Switzerland, so the order is a server convention. US then GB is
defensible:

- it is what `concept.display` already is in the file (both importers derive it US first), so with no language both
  servers already answered `Ampule`; only plain `en` gave the GB term here, by release order;
- the International edition, from which these English descriptions come, displays US English in both servers;
- the IG's own ValueSet (`http://fhir.ch/ig/ch-term/ValueSet/UnitCode` 3.4.0, in the request) gives the concept the
  English designation `en-US` `Ampule`.

The tx.fhir.org recording (`Ampoule`, edition 20230607, October 2026) came from a FHIRsmith before the dialect rule,
which took the first preferred synonym stored.

This server's `Ampoule` came from `$validate-code`'s path for a ValueSet concept that has a display of its own: it
took the first English synonym of the lookup designations, in release order. With the lookup order of behaviour A it
is the edition's display; a request for a dialect now takes the synonym tagged with it first (`en-GB`: `Ampoule`).

### Verdict

MATCH (implemented). ch-core #88 now equals JS.

## Behaviour C: inami #31, "22253016 is a SNOMED CT description id"

Only the redesign/405 JS engine emits it: `tx/sqlite-v2/snomed.js` `_locate` / `_descriptionIdMessage` (lines
100-119), commit `a5d35afe`, which is not in FHIRsmith main (`git merge-base --is-ancestor` fails). `cs-snomed.js`
has no such message, and the tx.fhir.org recording has the one `Unknown_Code_in_Version` error, as this server.

It is a useful hint (a description id pasted as a code is a common mistake, and the partition digits `01` identify
one without a lookup), but it is behaviour of neither upstream main nor tx.fhir.org.

Verdict: do not follow (not implemented). Suggest it upstream to main if wanted; inami #31 stays an expected
difference from the JS engine.

## What this branch does

Branch `task85a-dialects`, two commits:

1. `2b03beb` expansions: the display reference sets and their order are read from the file's meta
   `displayContexts` (`relations`, `preferred`), as the JS engine reads them; a SNOMED CT file without it falls back
   to US English, as that engine does. No table in this server and no change to the file format. Per language the
   synonym the first display set prefers, then each other English dialect's preferred term under its tag
   (`src/edition/facts.rs` `significant_designations`). The ignored test that pinned the old choice is replaced.
2. `d8c3c4c` lookup and validate-code: the designations (and the list of valid displays in a wrong-display message,
   `display_terms`) in display-set order, the second preferred English synonym tagged with its dialect
   (`lookup_order`); in `$validate-code`, a ValueSet concept's display for a dialect request takes the synonym tagged
   with that dialect first (`src/engine/validate.rs`). The message count stays the number listed.

The dialect table is cs-snomed.js `LANGUAGE_REFSET_DIALECTS` (six English tags); `_dialectDisplay` (the term for an
explicit `en-GB` / `en-US` request) now covers all six instead of US and GB.

Tests (ignored, run by the gate with `--include-ignored`):
`expansion_lists_the_display_dialect_synonym_then_other_dialects_by_tag`,
`lookup_lists_preferred_synonyms_in_display_reference_set_order`,
`value_set_display_in_plain_english_is_the_display_dialect_term`, `wrong_display_message_tags_the_other_dialect_term`
(`tests/editions.rs`, International 20250201 and Netherlands 20260930 files).

## Effect on the R4 replay

See the verification section of the task report: of the 14 calls, 11 now equal JS (ch-core #88 and the ten dk core
expansions); dk core #89, #91 and iknl #22 differ from JS only by the count (upstream wrong); inami #31 is behaviour C
(not followed). No call that equalled JS before differs now.

Not verified here: the UK 2026 and Australian files (not in the test fixtures) beyond the replay and official suites;
an `en-US` request against the UK edition.
