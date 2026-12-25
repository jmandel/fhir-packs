# Replay labels: status-81 to status-85

What changed between the two status runs, call by call. Run directories: `../.agent-scratch/fhirsmith-next/runs/status-81` and `runs/status-85`; ledgers `publisher-r{4,5}/labels.jsonl` in each.

| | status-81 | status-85 |
|---|---|---|
| Rust binary | `faccf1d` on v5 edition files (`config/replay.local.json`) | `477f3a9` on tx-terminology/1 files (`config/replay.t1.local.json`) |
| JS oracle | `engine-pr-fixes/cut` `32e35f4d` (sqlite-v2 v5 files) | `engine-pr-fixes/cut-spike` `b0cea4fa`, branch `fix/405-au-loinc` (tx-terminology/1 files) |
| R4 strict match vs JS | 3,473 of 3,534 | 3,472 of 3,534 |
| R5 strict match vs JS | 203 of 206 | 203 of 206 |

## What changed on the Rust side

The Rust answer bodies of status-81 and status-85 were compared call by call (all 3,534 R4 calls). Apart from per-response values (expansion identifier and timestamp, `$cache-control` ids, the `Validated ... in N microseconds` diagnostic), the only differences are the UK edition version, 20230412 to 20261021 (task 83): 17 `metadata` calls (`codeSystem[].version[].code`) and 2 `CodeSystem?search` calls. No label depends on these. Every label change below comes from the JS oracle: in each changed call the Rust answer is the same as in status-81, and the new JS answer is different from the old JS answer.

R5: no label changed.

## R4 calls now counted against this server (14)

In all 14, this server gives the answer the old JS gave; the new JS gives another.

| n | Call | Operation | Old label | What the new JS does |
|---|---|---|---|---|
| 811, 816, 822, 825, 827, 1363, 1367, 1373, 1375, 1381 | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #28, #33, #39, #42, #44, #580, #584, #590, #592, #598 | `ValueSet/$expand` with `includeDesignations` | recording differs | A. Adds a designation with language `en-GB` for the GB-preferred synonym where it differs from the US-preferred one (e.g. 59181002: `Oxygen analyser` en-GB beside `Oxygen analyzer`), and orders the English synonyms by the edition's display reference sets (US then GB), so where this server lists `Nursing home` the new JS lists `Long term care facility` (en) then `Nursing home` (en-GB). |
| 872, 874 | same IG #89, #91 | `ValueSet/$batch-validate-code` | recording differs | A, in the message: the valid displays are listed with `(en-GB)` on the GB term (`'Asylum seekers centre' (en-GB)`), and the count says one fewer choice than it lists (`one of 2 choices:` followed by three). |
| 2764 | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #22 | `ValueSet/$batch-validate-code` | match | A, in the message, as 872. This server's answer equals the recording. |
| 520 | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #88 | `ValueSet/$validate-code`, `displayLanguage=en` | recording differs | B. For 732978007 in the Swiss edition 20260607 the display is `Ampule` (US); this server and the tx.fhir.org recording (edition 20230607) give `Ampoule`. |
| 341 | `inami.fhir.be.ereferral@release-3.0.0~hl7-be` #31 | `ValueSet/$batch-validate-code` | recording differs | C. For the unknown code 22253016 adds an information issue `22253016 is a SNOMED CT description id (of the concept 12992000 \|Mediastinoscopy\|), not a concept id`. |

Causes, from the JS history between `32e35f4d` and `b0cea4fa`:

- A and B: FHIRsmith main `12de6896` ("auth fix and SCT language fix", 2026-11-19, merged into the branch) changed `tx/cs/cs-snomed.js`: designations are tagged with the dialect of the language reference set that prefers them, and each edition has an ordered list of display reference sets (`_displayRefsetOrder`: International, US and the test edition US; UK GB; Australia AU, GB, US; Canada CA, US, GB; New Zealand and Ireland their own, then GB, US; every other edition US then GB). The branch ports this to its engine (`4b5faa08` "choose the display by English dialect, as cs-snomed.js does", `4e31293a` "main's display reference sets per edition"), and the importers write the order into the file as meta `displayContexts.relations` (the Swiss, Danish, Belgian and Dutch files say `[US, GB]`, the International file `[US]`). This server does not read `displayContexts`; it has its own dialect rule (task 32, `7a384c5`, the #407 rule) and lists one English synonym. Rust is unchanged; the reference moved. The tx.fhir.org recordings (2026-10) still match this server, so they predate the change.
- C: the branch's tx-terminology/1 commit `a5d35afe` (`tx/sqlite-v2/snomed.js` `_descriptionIdMessage`): a SNOMED CT code that is no concept but is a description id in the file (`item.external_id`) gets that message. FHIRsmith main's `cs-snomed.js` has no such message, and the tx.fhir.org recording has one issue, as this server.

Not fixed here. A and B change the designations and displays of SNOMED CT answers across editions and need FHIRsmith main's per-edition display order and dialect tagging, read either from `displayContexts` or from a table as main has; that is a change to the SNOMED CT designation code, not a small fix, and it could change official-suite answers that pass now (not tried). C is a feature of the JS engine only. Proposed in AGENDA.md as follow-up 85A (unnumbered until the coordinator assigns it).

## R4 calls no longer counted against this server (15)

In all 15 the new JS now gives this server's answer. The field changes below are read from the two JS answers; the commit named for 2748, 2749 and 423, 424 is inferred from the commit subjects, not bisected.

| n | Call | Operation | Old label | What changed in JS |
|---|---|---|---|---|
| 2934, 802 | `ch.fhir.ig.ch-health-dossier@fix-user-4-tcu~ehealthsuisse` #15; `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #19 | `CodeSystem?search` | ours-wrong | Search entries for versionless code systems (`x-urls`, `x-mimetypes`) no longer carry `"version": null` (FHIRsmith #408). |
| 567, 570 | `hl7.fhir.us.cancer-reporting@master` #12, #15 | `CodeSystem?search` | ours-wrong | Same `"version": null` change for M49 and BCP 13 entries. |
| 810, 815, 1354, 1366, 1372 | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #27, #32, #571, #583, #589 | `ValueSet/$expand` (422) | ours-wrong | JS now adds the second issue (warning, `invalid`, `version-error`) that this server gives for a code system version that is not available. |
| 2748, 2749 | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #6, #7 | `ValueSet/$expand` | ours-wrong | An unknown SNOMED CT concept in a `concept in` filter is a warning with `used-codesystem` (#6), and #7 now fails on the later include's unknown code system, as this server does (`4c3bac3e` "read a `concept in` list code by code"). |
| 2827 | same IG #85 | `ValueSet/$validate-code` | ours-wrong | Message and issues for a code system version that cannot be found now as this server's (one issue, `not-found`). |
| 423, 424 | `inami.fhir.be.ereferral@release-3.0.0~hl7-be` #113, #114 | `ValueSet/$expand`, `displayLanguage=en` | ours-wrong | The 48 displays JS gave in GB spelling under the pre-#407 dialect rule are now US, as this server's (`4b5faa08`). |

## Calls still counted against this server whose kind changed (not label changes)

- 1382 (dk core #599, `$expand`): was "ordering only", now "other values" (`expansion.contains[].designation` and extension fields): the dialect designations of A on top of the earlier ordering difference.
- 2838, 2847 (iknl #96, #105, `ValueSet/$validate-code`): was "status": JS answered 422, now 200 with `not-in-vs` issues; this server answers 200 without them.
- 2859 (iknl #117): was "status": JS answered 422, now 200 without issues; this server answers 200 with a `vs-invalid` issue.
