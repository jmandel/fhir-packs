# Server behavior gaps on 18 November 2026 UTC

This is a per-call difference inventory for an earlier binary, not a list of missing features. Missing features are in [docs/not-implemented.md](../not-implemented.md); current counts are in [STATUS.md](../../STATUS.md). The official counts here cover 1,516 of the 1,806 published cases (39 of 47 suites).

This is a snapshot of replay R27/R5-2 and official Q19/Q5-2 for binary `86f91741c5b51c74b18e3271bbefafc1db9e6fff1e6276ca205df7008e6d4239`. Counts use HTTP calls for Publisher and test occurrences for the official suite. A single provider can affect several tests, and both releases reuse official fixtures.

## Newly checked R5 behavior

| Probe on an inline complete CodeSystem | Local result | Live tx-dev result |
|---|---|---|
| Request declared integer property by code `weight` or by `*` | HTTP 200, returns 7 | Same |
| Request the same property by its declared formal URI | HTTP 200, silently omits the property | Same |
| `exclude-system` names the single included system | 422 unsupported | 400 unsupported |
| `excludePostCoordinated=true` on a simple one-code system | 422 unsupported | 200, returns the ordinary code |

The property URI case is a reproducible projection defect against the [R5 operation definition](https://hl7.org/fhir/R5/valueset-operation-expand.html). The latter two cases identify option support. The single-code probe establishes no general upstream behavior for post-coordinated input. All 15 [prior wire regressions](../../tests/r5_expand_wire.py) pass locally on this binary.

## Official comparisons

Each release lists 1,516 occurrences: 1,474 pass, 27 comparison failures, 13 Java pre-dispatch errors and 2 skips. The named-edition controls and the 13 independent HTTP checks are separate from the official score.

| Release | Cause | Tests | Every occurrence (suite/name) |
|---|---|---:|---|
| R4 | snomed-default-release | 22 | `tx.fhir.org/snomed-validation-1`, `tx.fhir.org/snomed-expand-active`, `tx.fhir.org/snomed-expand-inactive`, `tx.fhir.org/snomed-expand-moduleid-1`, `tx.fhir.org/snomed-expand-moduleid-2`, `tx.fhir.org/snomed-expand-moduleid-3`, `tx.fhir.org/snomed-expand-moduleid-4`, `tx.fhir.org/snomed-expand-property-1`, `tx.fhir.org/snomed-expand-property-2`, `tx.fhir.org/snomed-validate-active-bad`, `tx.fhir.org/snomed-validate-active-good`, `tx.fhir.org/snomed-validate-inactive-bad`, `tx.fhir.org/snomed-validate-inactive-good`, `tx.fhir.org/snomed-validate-moduleid-bad`, `tx.fhir.org/snomed-validate-moduleid-good`, `tx.fhir.org/snomed-validate-property-bad`, `tx.fhir.org/snomed-validate-property-good`, `bugs/sct-parse`, `bugs/sct-parse-pc`, `bugs/sct-display-1`, `bugs/sct-display-2`, `bugs/sct-msg-4` |
| R4 | runner-alternative-response | 13 | `simple-cases/simple-expand-enum-bad`, `simple-cases/simple-expand-enum-invalid`, `simple-cases/simple-expand-isa-invalid`, `overload/expand-enum-bad`, `loinc/loinc-expand-enum-bad`, `loinc/loinc-expand-enum-invalid`, `loinc/loinc-expand-enum-invalid-check-digit`, `loinc/loinc-expand-isa-invalid`, `loinc/loinc-expand-isa-invalid-check-digit`, `snomed/snomed-expand-enum-invalid`, `snomed/snomed-expand-enum-invalid-check-digit`, `snomed/snomed-expand-isa-invalid`, `snomed/snomed-expand-isa-invalid-check-digit` |
| R4 | skipped by runner | 2 | `UCUM/expand-ucum-all-5`, `bugs/sct-msg-5` |
| R4 | VSAC binding pins CDCREC 1.2; fixture expects 1.3 | 1 | `bugs/undefined` |
| R4 | provider-unavailable | 1 | `tx.fhir.org/hgvs-expand-all` |
| R4 | runner-extension-removal | 1 | `bugs/cpt-1000` |
| R4 | source-order | 1 | `bugs/cpt-100` |
| R4 | version-inventory | 1 | `bugs/sct-ver` |
| R5 | snomed-default-release | 22 | `tx.fhir.org/snomed-validation-1`, `tx.fhir.org/snomed-expand-active`, `tx.fhir.org/snomed-expand-inactive`, `tx.fhir.org/snomed-expand-moduleid-1`, `tx.fhir.org/snomed-expand-moduleid-2`, `tx.fhir.org/snomed-expand-moduleid-3`, `tx.fhir.org/snomed-expand-moduleid-4`, `tx.fhir.org/snomed-expand-property-1`, `tx.fhir.org/snomed-expand-property-2`, `tx.fhir.org/snomed-validate-active-bad`, `tx.fhir.org/snomed-validate-active-good`, `tx.fhir.org/snomed-validate-inactive-bad`, `tx.fhir.org/snomed-validate-inactive-good`, `tx.fhir.org/snomed-validate-moduleid-bad`, `tx.fhir.org/snomed-validate-moduleid-good`, `tx.fhir.org/snomed-validate-property-bad`, `tx.fhir.org/snomed-validate-property-good`, `bugs/sct-parse`, `bugs/sct-parse-pc`, `bugs/sct-msg-5`, `bugs/sct-display-1`, `bugs/sct-display-2` |
| R5 | runner-alternative-response | 13 | `simple-cases/simple-expand-enum-bad`, `simple-cases/simple-expand-enum-invalid`, `simple-cases/simple-expand-isa-invalid`, `overload/expand-enum-bad`, `loinc/loinc-expand-enum-bad`, `loinc/loinc-expand-enum-invalid`, `loinc/loinc-expand-enum-invalid-check-digit`, `loinc/loinc-expand-isa-invalid`, `loinc/loinc-expand-isa-invalid-check-digit`, `snomed/snomed-expand-enum-invalid`, `snomed/snomed-expand-enum-invalid-check-digit`, `snomed/snomed-expand-isa-invalid`, `snomed/snomed-expand-isa-invalid-check-digit` |
| R5 | skipped by runner | 2 | `UCUM/expand-ucum-all-4`, `bugs/sct-msg-4` |
| R5 | provider-unavailable | 1 | `tx.fhir.org/hgvs-expand-all` |
| R5 | r5-common-units | 1 | `UCUM/expand-ucum-canonical` |
| R5 | runner-extension-removal | 1 | `bugs/cpt-1000` |
| R5 | source-order | 1 | `bugs/cpt-100` |
| R5 | version-inventory | 1 | `bugs/sct-ver` |

## R4 Publisher differences

Every strict mismatch appears once below. Sequence ranges are inclusive.

| Disposition | Calls | Adjudicated cause | All build and sequence IDs |
|---|---:|---|---|
| Historical reference differs from pinned worker | 18 | Unavailable CAP eCC rejected with the pinned provider-resolution issue | `hl7.fhir.us.cancer-reporting@master` #3–10, 215–224 |
| Historical reference differs from pinned worker | 8 | Both LOINC releases reproduce the validation fields; only the historical execution trace remains on 2.81 | `hl7.fhir.us.cancer-reporting@master` #19, 28, 37–38, 195–197, 203 |
| Historical reference differs from pinned worker | 7 | Both release-controlled bodies match the pinned worker; the March capture returns a different active SNOMED description and a historical execution trace | `hl7.fhir.us.cancer-reporting@master` #18, 25–27, 34–35, 210 |
| Historical reference differs from pinned worker | 5 | Both US editions reproduce the pinned rejection; history reports the edition at top level and repeats membership details in the summary | `hl7.fhir.us.cancer-reporting@master` #29, 43, 55, 57–58 |
| Historical reference differs from pinned worker | 5 | CAP code is explicitly listed; both workers match the missing-provider rejection, while history adds a membership warning | `hl7.fhir.us.cancer-reporting@master` #92, 121, 160, 181, 200 |
| Historical reference differs from pinned worker | 4 | Both release-controlled bodies match the pinned worker; the March capture adds a historical execution trace | `hl7.fhir.us.cancer-reporting@master` #22, 33, 36, 209 |
| Historical reference differs from pinned worker | 4 | Both US editions reproduce the pinned missing-provider rejection; history changes version placement and membership diagnostics | `hl7.fhir.us.cancer-reporting@master` #46, 87, 207–208 |
| Historical reference differs from pinned worker | 3 | Unsupported SNOMED operand rejected during preparation with the pinned validation issue | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #96, 105, 117 |
| Historical reference differs from pinned worker | 2 | Both LOINC releases match the pinned rejection; history reports the edition at top level and repeats individual membership details in the summary | `hl7.fhir.us.cancer-reporting@master` #198, 201 |
| Historical reference differs from pinned worker | 2 | Pinned worker selects the CBS display on both International editions; history displays its SNOMED companion | `hl7.fhir.nl.gf@bulk-export~minvws` #60<br>`nl.generiekefuncties.csd@spee-redige~minvws` #51 |
| Historical reference differs from pinned worker | 2 | Unknown SNOMED filter concept rejected with the pinned expansion issue | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #6–7 |
| Historical reference differs from pinned worker | 2 | Same-session pinned worker matches the unknown-version issue and summary; history adds an unversioned missing-system sentence | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #97, 106 |
| Historical reference differs from pinned worker | 1 | Both release-controlled workers honor the explicit US 20230301 ValueSet include; the capture reports US 20250301 with a historical trace | `hl7.fhir.us.cancer-reporting@master` #32 |
| Historical reference differs from pinned worker | 1 | UCUM designations match the pinned worker for all 1,000 rows | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #596 |
| Intentional policy or representation | 126 | Only the historic timestamped validation execution trace differs | `hl7.fhir.us.cancer-reporting@master` #13–14, 20–21, 30–31, 39, 42, 45, 48–49, 52, 59, 61–63, 65–67, 69–71, 73–75, 77–79, 81–83, 85–86, 89–91, 93–94, 97–117, 119–120, 122–123, 125–134, 136–137, 139–140, 142–151, 153–159, 161–162, 164–177, 179–180, 182–185, 187–194, 199, 202 |
| Intentional policy or representation | 16 | Unlisted CAP code is provably outside the explicit include; history and pinned worker treat the missing provider as blocking membership | `hl7.fhir.us.cancer-reporting@master` #60, 64, 68, 72, 76, 80, 84, 118, 124, 135, 138, 141, 152, 163, 178, 186 |
| Intentional policy or representation | 13 | Exact total returned with the same page identities; historical total omitted | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #142<br>`ch.fhir.ig.ch-health-dossier@fix-user-4-tcu~ehealthsuisse` #128<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #264<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #604<br>`hl7.fhir.nl.gf@bulk-export~minvws` #74<br>`hl7.fhir.us.cancer-reporting@master` #212<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #157<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #112, 121<br>`nictiz.nl.gbb@_generated_main~Nictiz` #105<br>`nl.generiekefuncties.csd@spee-redige~minvws` #93<br>`tw.gov.mohw.cdc.nidrs@main~fhir-nidrs` #301, 310 |
| Intentional policy or representation | 12 | Unknown listed-code warnings added; expansion rows and total match | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #33, 39, 42, 44, 590, 592, 598–599<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #30, 32, 110–111 |
| Intentional policy or representation | 9 | Valid companion coding survives an unavailable system | `hl7.fhir.us.cancer-reporting@master` #40–41, 47, 50–51, 53–54, 88, 96 |
| Intentional policy or representation | 6 | Explicit CAP list excludes the submitted code independently of the unavailable CodeSystem; history and pinned worker mark membership indeterminate | `hl7.fhir.us.cancer-reporting@master` #44, 56, 95, 204–206 |
| Intentional policy or representation | 5 | Installed-edition pinned diagnostics suggest verified inactive designations; candidate keeps only active labels | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #53–54, 56, 69, 81 |
| Intentional policy or representation | 4 | Different first page of the same verified complete SNOMED selection | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #580<br>`nictiz.nl.gbb@_generated_main~Nictiz` #103–104, 107 |
| Intentional policy or representation | 3 | Batch entries match singles; release identifiers and verified inactive display suggestions differ | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #89, 91<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #31 |
| Intentional policy or representation | 2 | Belgian-pinned supplement rejected against International edition | `inami.fhir.be.ereferral@release-3.0.0~hl7-be` #113–114 |
| Intentional policy or representation | 2 | Historical versionless search entry serialized an explicit null version | `ch.fhir.ig.ch-health-dossier@fix-user-4-tcu~ehealthsuisse` #15<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #19 |
| Intentional policy or representation | 1 | Explicit finite page served despite historical total-size ceiling | `hl7.fhir.us.cancer-reporting@master` #211 |
| Intentional policy or representation | 1 | Explicit page of an unclosed grammar expansion | `hl7.fhir.us.cancer-reporting@master` #213 |
| Intentional policy or representation | 1 | UCUM grammar exposes common units in an explicitly unclosed expansion | `hl7.fhir.us.cancer-reporting@master` #214 |
| Intentional policy or representation | 1 | Active ISO subdivision release and expansion parameters match pinned worker | `hl7.fhir.us.cancer-reporting@master` #228 |
| Intentional policy or representation | 1 | The imported clause omits its version; history and pinned worker assert a mismatch with 'undefined', while the candidate identifies the unavailable submitted edition | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #85 |
| Proved data difference | 228 | Returned version differs | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #15, 23, 26, 45, 81, 97, 126, 128<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #37, 56–62, 87, 95–96, 109, 112, 114–116, 132, 146, 197<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #51, 54, 60, 62, 64–66, 68, 72, 74, 79, 84, 86<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #16–17, 19, 30, 34, 39<br>`hl7.fhir.nl.gf@bulk-export~minvws` #27, 29–34, 36, 41–43, 50–55, 59<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #20–21, 23, 26–27, 30, 32, 35, 37–38, 41–47, 51–52, 55, 57–64, 66–68, 70, 83, 109, 124–125, 127, 129–132, 136–137, 142–144, 150–155, 160, 164, 166, 168–170<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #4–6, 9–11, 14–22, 25–29, 43, 48–49, 52, 54, 56–57, 66, 68–69, 74, 78–87, 90–91, 93, 95–98, 100, 108–109<br>`johnmoehrke.testbinary.example@main~JohnMoehrke` #13, 37<br>`nictiz.nl.gbb@_generated_main~Nictiz` #95–97, 100–101<br>`nl.generiekefuncties.csd@spee-redige~minvws` #18, 20–25, 27, 32–34, 41–46, 50<br>`tw.gov.mohw.cdc.nidrs@main~fhir-nidrs` #4–10, 270–278, 285–286, 290–300, 303 |
| Proved data difference | 76 | Pinned worker reproduces the complete body on each respective edition | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #60–61, 88–89, 95<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #157, 215, 224<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #14, 33<br>`hl7.fhir.nl.gf@bulk-export~minvws` #28, 44–49, 56–58<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #74–80, 82, 112, 118, 120, 123, 126, 128, 139–141, 145–147<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #51, 53, 55, 58–59, 62–63, 73, 75–77, 92, 94, 101–107<br>`johnmoehrke.testbinary.example@main~JohnMoehrke` #4, 33–34<br>`nictiz.nl.gbb@_generated_main~Nictiz` #98–99, 102<br>`nl.generiekefuncties.csd@spee-redige~minvws` #19, 35–40, 47–49 |
| Proved data difference | 23 | Only the edition recorded in used-codesystem differs | `ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #16, 240, 251<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #8–10, 41–43<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #5, 8, 10–11, 14–16, 19, 159, 165, 167, 171–172, 174 |
| Proved data difference | 18 | Only the same-module SNOMED release identifier differs in batch entries | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #25, 34, 40, 43, 45, 55, 61, 63, 67, 73, 83, 85, 87, 95<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #22, 28, 36<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #46 |
| Proved data difference | 13 | Identical unknown-code rejection except for the SNOMED edition in the diagnostic | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #82, 88, 90<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #8, 12–13, 23–24, 64, 70–71, 88–89 |
| Proved data difference | 12 | Earlier edition rejected a code recognized in a later edition | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #39–40, 65, 119, 121–122, 135, 138, 148–149, 156, 158 |
| Proved data difference | 9 | Pinned ISO alpha-2 provider includes additional former, reserved or user-assigned codes | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #140<br>`ch.fhir.ig.ch-health-dossier@fix-user-4-tcu~ehealthsuisse` #126<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #262<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #602<br>`hl7.fhir.nl.gf@bulk-export~minvws` #72<br>`hl7.fhir.us.cancer-reporting@master` #226<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #119<br>`nl.generiekefuncties.csd@spee-redige~minvws` #91<br>`tw.gov.mohw.cdc.nidrs@main~fhir-nidrs` #308 |
| Proved data difference | 7 | Nested Coding versions match the pinned worker on each respective edition | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #123<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #38<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #73, 116<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #65, 67, 99 |
| Proved data difference | 6 | Pinned validation reproduces all ordered batch entries on each respective edition | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #13, 24<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #31, 33, 44–45 |
| Proved data difference | 5 | Search catalogue membership differs | `ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #14<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #49<br>`hl7.fhir.us.cancer-reporting@master` #12, 15, 23 |
| Proved data difference | 5 | Same unresolved CodeSystem version, reported available-version inventories differ | `dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #27, 32, 571, 583, 589 |
| Proved data difference | 5 | Different bound edition and returned expansion membership | `iknl.fhir.r4.pzp@questionnaire-update~IKNL` #12, 161–163, 173 |
| Proved data difference | 4 | LOINC displays match their respective 2.82 and 2.83 native release tables | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #20, 135<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #7, 40 |
| Proved data difference | 4 | Only verified LOINC display and edition fields or SNOMED release identifiers differ in batch entries | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #24<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #38<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #15, 18 |
| Proved data difference | 2 | ISO country displays match the pinned provider under the same 2018 label | `hl7.fhir.us.cancer-reporting@master` #225, 227 |
| Replay transformation | 21 | Historical cache rejection versus a replay-issued session | `de.fhir.medication@beispiel-dezimalgenauigkeit~hl7germany` #714–717, 720–721, 724–726, 733, 736–739, 742–748 |
| Replay transformation | 1 | Truncated Belgian upload; restored session reproduces total and every ordered page row | `inami.fhir.be.ereferral@release-3.0.0~hl7-be` #116 |
| Service capability difference | 23 | Instance metadata and advertised REST capabilities differ | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #1<br>`ch.fhir.ig.ch-health-dossier@fix-user-4-tcu~ehealthsuisse` #1, 13<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #1, 12<br>`de.fhir.medication@beispiel-dezimalgenauigkeit~hl7germany` #1, 696<br>`de.fhir.medication@main~hl7germany` #1, 696<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #1, 17, 561<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #1<br>`hl7.fhir.nl.gf@bulk-export~minvws` #1<br>`hl7.fhir.us.cancer-reporting@master` #1, 11, 16<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #1<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #1<br>`johnmoehrke.testbinary.example@main~JohnMoehrke` #1<br>`nictiz.nl.gbb@_generated_main~Nictiz` #1<br>`nl.generiekefuncties.csd@spee-redige~minvws` #1<br>`tw.gov.mohw.cdc.nidrs@main~fhir-nidrs` #1 |
| Service capability difference | 17 | Terminology catalogs and advertised capabilities differ | `ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch` #2<br>`ch.fhir.ig.ch-health-dossier@fix-user-4-tcu~ehealthsuisse` #2<br>`ch.fhir.ig.ch-vacd@410_433-export-document-operation-no-patient-identified~hl7ch` #2<br>`de.fhir.medication@beispiel-dezimalgenauigkeit~hl7germany` #2<br>`de.fhir.medication@main~hl7germany` #2<br>`dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure` #2, 562<br>`hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org` #2<br>`hl7.fhir.nl.gf@bulk-export~minvws` #2<br>`hl7.fhir.us.cancer-reporting@master` #2, 17<br>`iknl.fhir.r4.pzp@questionnaire-update~IKNL` #2<br>`inami.fhir.be.ereferral@release-3.0.0~hl7-be` #2<br>`johnmoehrke.testbinary.example@main~JohnMoehrke` #2<br>`nictiz.nl.gbb@_generated_main~Nictiz` #2<br>`nl.generiekefuncties.csd@spee-redige~minvws` #2<br>`tw.gov.mohw.cdc.nidrs@main~fhir-nidrs` #2 |

## R5 Publisher differences

Every strict mismatch appears once below. Sequence ranges are inclusive.

| Disposition | Calls | Adjudicated cause | All build and sequence IDs |
|---|---:|---|---|
| active-designations | 3 | Wrong-display suggestions omit an inactive SNOMED designation; edition also changes | `silfhirprofileig@medication-administration-profile~savannahghi` #168, 173–174 |
| catalog | 1 | LOINC search lists the installed editions, including historical 2.77 in the recording | `silfhirprofileig@medication-administration-profile~savannahghi` #18 |
| discovery | 2 | CapabilityStatement describes a different server instance | `silfhirprofileig@medication-administration-profile~savannahghi` #1, 14 |
| discovery | 1 | Terminology capabilities describe the installed catalog | `silfhirprofileig@medication-administration-profile~savannahghi` #2 |
| edition | 10 | Resolved terminology version changes | `silfhirprofileig@medication-administration-profile~savannahghi` #148–150, 152, 154–156, 162, 165, 171 |
| edition | 8 | Diagnostic names the resolved terminology version | `silfhirprofileig@medication-administration-profile~savannahghi` #132–133, 144, 147, 159, 163, 169–170 |
| edition | 4 | Coding in returned CodeableConcept echoes the resolved terminology version | `silfhirprofileig@medication-administration-profile~savannahghi` #160–161, 164, 166 |
| pinned-behavior | 2 | Missing contact-point CodeSystem makes inferSystem indeterminate (422) | `silfhirprofileig@medication-administration-profile~savannahghi` #138–139 |
| pinned-behavior | 2 | Pinned ICD-11 emits entity IDs and separate classificationCode properties | `silfhirprofileig@medication-administration-profile~savannahghi` #180, 184 |
| pinned-behavior | 1 | Recorded failed validation additionally echoes inactive and DISCOURAGED status | `silfhirprofileig@medication-administration-profile~savannahghi` #151 |
| profile-and-total | 2 | Same-edition page matches; candidate adds exact total and installed supplement provenance | `silfhirprofileig@medication-administration-profile~savannahghi` #182, 186 |

## Requested CodeSystems or editions the candidate could not resolve

R4 emitted these issues in 1,677 distinct calls for 21 distinct system/version targets. R5 emitted them in 38 calls for 20 targets. Counts include successful parity with the original rejection. They cover emitted structured UNKNOWN_CODESYSTEM, UNKNOWN_CODESYSTEM_VERSION and unknown-system inference issues in both complete Publisher runs. Each row counts unique calls for the target, including nested batch issues. A call can mention multiple targets. A spelling, relative URL, example namespace or private resource can be the cause. This is an inventory of failed resolutions, not a list of providers to implement.

| Release | Requested system | Requested version in issue | Calls | Strict match | Strict mismatch | No historical body |
|---|---|---|---:|---:|---:|---:|
| R4 | `https://fhir.kbv.de/CodeSystem/KBV_CS_SFHIR_BMP_DOSIEREINHEIT` | — | 1365 | 1362 | 3 | 0 |
| R4 | `http://cap.org/eCC` | — | 181 | 0 | 181 | 0 |
| R4 | `https://specifications.openehr.org/fhir/codesystem-instruction_states` | — | 46 | 46 | 0 | 0 |
| R4 | `urn:oid:2.16.840.1.113883.2.4.3.11.22.472` | — | 23 | 23 | 0 | 0 |
| R4 | `urn:ihe:event-type-code` | — | 14 | 14 | 0 | 0 |
| R4 | `http://nictiz.nl/fhir/NamingSystem/organization-type` | — | 6 | 6 | 0 | 0 |
| R4 | `urn:oid:1.3.6.1.4.1.19376.1.2.3` | — | 6 | 6 | 0 | 0 |
| R4 | `http://ehealth.sundhed.dk/cs/poa-privilege` | — | 5 | 5 | 0 | 0 |
| R4 | `http://terminology.hl7.org/CodeSystem/data-absent-reason` | 11.0.2 | 5 | 0 | 5 | 0 |
| R4 | `urn:oid:2.16.840.1.113883.2.4.3.120.5.3` | 2019-07-02 | 4 | 3 | 1 | 0 |
| R4 | `urn:e-health-suisse:event-type-code` | — | 4 | 4 | 0 | 0 |
| R4 | `http://profiles.ihe.net/fhir/ihe.securityTypes/CodeSystem/securityTypes` | — | 3 | 3 | 0 | 0 |
| R4 | `urn:oid:2.16.840.1.113883.2.4.3.27.15.5` | 2019-07-02 | 3 | 2 | 1 | 0 |
| R4 | `urn:oid:2.16.840.1.113883.2.4.6.7` | 2020-10-23T00:00:00 | 3 | 2 | 1 | 0 |
| R4 | `urn:oid:2.51.1.1` | — | 2 | 2 | 0 | 0 |
| R4 | `urn:oid:2.16.840.1.113883.2.4.6.7` | — | 2 | 2 | 0 | 0 |
| R4 | `http://dicom.nema.org/resources/ontology/DCMUID` | — | 1 | 1 | 0 | 0 |
| R4 | `http://forum-datenaustausch.ch/tariff` | — | 1 | 1 | 0 | 0 |
| R4 | `http://forum-datenaustausch.ch/tariff/030` | — | 1 | 1 | 0 | 0 |
| R4 | `https://www.iso.org/obp/ui/#iso:code:3166:DK` | — | 1 | 1 | 0 | 0 |
| R4 | `urn:oid:2.16.840.1.113883.2.4.3.11.22.218` | — | 1 | 1 | 0 | 0 |
| R5 | `/orgs/SIL/ValueSet/KNC4Drugs/` | — | 8 | 8 | 0 | 0 |
| R5 | `http://hl7.org/fhir/CodeSystem/contact-point-system` | — | 4 | 3 | 1 | 0 |
| R5 | `http://hl7.org/fhir/CodeSystem/contact-point-use` | — | 4 | 3 | 1 | 0 |
| R5 | `/orgs/SIL/ValueSet/KNC4Investigations/` | — | 4 | 4 | 0 | 0 |
| R5 | `http://hl7.org/fhir/CodeSystem/v2-0131` | — | 3 | 3 | 0 | 0 |
| R5 | `http://hl7.org/fhir/v2/0203` | — | 1 | 1 | 0 | 0 |
| R5 | `http://terminology.hl7.org/CodeSystem/route-codes` | — | 1 | 1 | 0 | 0 |
| R5 | `http://loinc.org/` | — | 1 | 1 | 0 | 0 |
| R5 | `http://example.org/CodeSystem/composition-type` | — | 1 | 1 | 0 | 0 |
| R5 | `http://example.org/CodeSystem/section-codes` | — | 1 | 1 | 0 | 0 |
| R5 | `http://example.org/fhir/CodeSystem/AdditionalInstructions` | — | 1 | 1 | 0 | 0 |
| R5 | `http://example.org/fhir/CodeSystem/MedicationAdministrationMethod` | — | 1 | 1 | 0 | 0 |
| R5 | `http://terminology.hl7.org/CodeSystem/task-status` | — | 1 | 1 | 0 | 0 |
| R5 | `http://terminology.hl7.org/CodeSystem/task-input-type` | — | 1 | 1 | 0 | 0 |
| R5 | `http://terminology.hl7.org/CodeSystem/task-output-type` | — | 1 | 1 | 0 | 0 |
| R5 | `http://id.who.int/icd/release/11/beta/ichi` | — | 1 | 1 | 0 | 0 |
| R5 | `https://ocl-testing-api.savannahghi.org/fhir/CodeSystem/KNC4Investigations` | — | 1 | 1 | 0 | 0 |
| R5 | `https://ocl-testing-api.savannahghi.org/fhir/CodeSystem/KNC4Drugs` | — | 1 | 1 | 0 | 0 |
| R5 | `http://hl7.org/fhir/CodeSystem/dose-form` | — | 1 | 1 | 0 | 0 |
| R5 | `https://ocl-testing-api.savannahghi.org/orgs/SIL/CodeSystem/KNC4Drugs` | — | 1 | 1 | 0 | 0 |

## Remaining limits and evidence

- No Publisher mismatch in these two cohorts remains in the unclassified bucket. Fifteen R4 historical responses are unavailable; a separate live R4 tx-dev control matched all fifteen. R4 skipped 206 other-release inputs and one truncated request. R5 used one 206-call client chain. [Historical and live comparison](PUBLISHER-ADJUDICATION.md)
- The baseline lacked HGVS recognition. TX-044 adds reference-backed validation and the official whole-system expansion error on both endpoints. [Provider contract](../edition-providers.md#internal-provider-inventory) The baseline returned 38 R5 canonical-mass members. TX-046 pins the clinical canonical-filter inventory and reproduces all 68 published identities. [Handoff resolution](CORRECTNESS-HANDOFF.md) [Official evidence](../../benchmarks/r5-official-cases.json)
- The documented SNOMED ECL subset omits refset-field and description-as-member projections. ICD-11 MMS post-coordinated input and text filters are unsupported. Throughput on one profile does not establish bounded selection for arbitrary large intersections. [Provider coverage](../edition-providers.md)
- Raw sources: [R4 per-call ledger](../../../.agent-scratch/fhirsmith-next/runs/stored-groups-replay-r4/ledger.jsonl), [R5 adjudication](../../benchmarks/r5-publisher-adjudication.json), [R4 and R5 official runs](../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-02).
