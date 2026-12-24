# Broad Java issue-multiset audit · R4 · 2026-12-24

**60/80 exact controlled matches (75%), up from 51/80.** Ten cases reached parity and one fell out. Two verdict disagreements remain, both WASM errors on cases accepted by controlled Java. Do not treat a missing edition as evidence that a clinical code is invalid.

| Metric across the same 80 instances | Live 5e45c2e | Local candidate |
|---|---:|---:|
| **Exact normalized multiset vs controlled Java** | **51** | **60** |
| Unmatched Java / WASM occurrences | 26 / 42 | 17 / 31 |
| Zero WASM-only missing definitions | 71 | 71 |
| Unmatched missing-definition occurrences | 16 | 15 |
| Same pass/fail vs controlled Java | 73 | 78 |
| Exact multiset vs direct Java | 13 | 16 |
| Zero WASM-only missing definitions vs direct Java | 70 | 68 |
| Same pass/fail vs direct Java | 30 | 29 |

There were 152 controlled and 330 direct Java issues, including All OK. WASM went from 168 to 166. The unchanged 71/80 hides a shift. All unmatched profile and extension lookup failures disappeared. The remaining nine cases have seven external CodeSystem gaps, one undeclared ValueSet and one example Questionnaire. More accurate missing-provider diagnostics replace misleading fragment warnings. Ten candidate runs recorded runtime gaps, including exact matches. Median CLI memory rose from 76.22 to 106.28 MiB and the largest reading from 113.25 to 128.19 MiB with the full edition selection. This was a correctness run with a shared warm cache. Measure metadata overhead separately before shipping.

**Release concerns.** CARIN EOB regresses from a warning to an error because the required binding cannot be checked without ICD-10-CM. CRD Patient still returns an incorrect definitive negative for an imported race code. Prioritize the latter and publishing missing providers before claiming clinical parity. The unmodified live registry still uses the baseline engine.

## What ran

The sample index at [packs.fhir.me](https://packs.fhir.me/samples/index.json) reported generation `1798124579`. The harness fixes 16 release strata, checks R4, ready and OK against the snapshot, then takes the first five distinct indexed resource types per guide and the first official instance of each type. No substitutions or exclusions. The 80 cases span 26 types. Both engines receive identical JSON, including the original `meta.profile` in 69 cases. Eleven have no declared profile. These are instance tests, not 80 assertions of conformance to an explicitly forced profile.

* Sequence 16, snapshot `1637494c9056a8488417294471b4dc507f145d971816452e6392af43fd055009`. Live engine `1768bf9583e7a604bb7ed82c6cbcca161538a04e779a342b5fd77d6299715e2c`. The local replay uses an ephemeral test head over the same snapshot. Production leaf trust, Merkle reads and CLI validation remain active.
* Java 6.9.10 on OpenJDK 17, JAR SHA-256 `176e814c62e72820c4bdbbe0ad6998dcda038d7af32ad902aba97a4d58b9473c`. Two independent five-file JVM batches per guide. Each outcome is joined by its operationoutcome-file extension. Missing, repeated or unexpected inputs fail the report.
* Direct Java uses `-version 4.0.1 -ig <root> -tx https://tx.fhir.me/r4`. Controlled Java uses the loopback adapter removing only the obsolete JSON cache-id parameter, permits example URLs and sets `-sct us` for US guides or `-sct intl` otherwise. We retained both bundles. Direct Java emitted 149 cache-id diagnostics across 52 cases, and 13 cases explicitly rejected example URLs. The controls remove the visible protocol errors, but do not freeze the remote service or align every terminology release.
* CLI Range validation uses sct-us or sct-intl-20250201 plus loinc, rxnorm, ndc, unii, cpt, icd11-mms, icd11-foundation, icd11-icf and omop. Additional native Rust runs against live TX isolate a subset of differences. Native Rust follows Java 7.0.10, while the reference JAR is older.
* Compare severity, first expression (location fallback) and message ID. Without an ID, use issue code plus text. Strip path comments, whitespace and leading `$this.`, fold `.ofType(X)` into the choice name, preserve indices, repeated issues and All OK. Subtract one matching occurrence at a time. Identical class/path does not imply identical message prose or terminology evidence. A verdict fails on error or fatal. A missing-definition case has at least one unmatched WASM diagnostic for a missing canonical, profile, extension, questionnaire, ValueSet or CodeSystem/version. Shared misses and unreported coverage gaps can still exist.

## A · Pack fixes and boundaries

1. The graph visitor in `crates/pack-compose/src/resolve.rs` now retains unselected StructureDefinition and Questionnaire identities for full local compositions. `loader.rs` and `mount.rs` include their real entry metadata when constructing the validator. Bodies stay lazy. Empty selections use the verified manifest's actual FHIR version. Previously a placeholder with no FHIR version could not decode any structure. Explicit routes still win, the static selection stays unchanged, and selected-only sparse mounts retain their limits. Legacy locks without a composition directory do not acquire this index. This costs extra metadata reads and can open previously idle slots on first resource validation.
2. That fixes AU Patient and Observation (three data-absent-reason occurrences), IPS Patient (patient-citizenship), C-CDA Patient (race and ethnicity), Condition (assertedDate and profile), Practitioner, PractitionerRole and Organization (US Core profiles). It exposes additional terminology checks in C-CDA. The directory test verifies that instance-only definitions stay out of the lock.
3. `PackFetcher` in the runner makes local canonical and contained-target checks reachable. Raw external fetching remains disabled. The SDC QuestionnaireResponse gains the missing Java hint for 3921052v1.0. There is a cost in SDC ServiceRequest discussed below. Regression coverage checks a missing URL, a registered canonical, a wrong version and disabled raw access.
4. The routed branch in vendored FHIRsmith now respects bundled finite providers, including when a declaration has no concepts. Negative routes and version pins still apply. Metadata remains readable, but a not-present/example record cannot serve as a base code provider. The runner advertises a fragment only with actual fragment content. Tests exercise metadata, executable providers, genuine fragments and explicit pins. This resolves QI-Core Patient (OK) and IPS Patient (US) and removes the false fragment claim for Genomics HGNC. Absent external editions remain absent.
5. The pack ValueSet reader now defers to a stored logical definition when a listed expansion explicitly has fewer members than its total. A partial page cannot establish absence. The mCODE parent has 1,000 of 81,405 entries in VSAC 0.11.0. Both imported definitions pin RxNorm 06052023. Full listed expansions retain the point lookup path.

### Rechecking the earlier four

CARIN Patient-Patient1 is a transport artifact. Direct Java's cache record for PA contains the rejected cache-id, even though the final warning hides it. The controlled record for the same USPS ValueSet 7.0.0 returns Pennsylvania and both engines report All OK. Running the control only when the final outcome explicitly names cache-id missed this in the smaller audit. Genomics DiagnosticReport now agrees on HGNC:588. CARIN ExplanationOfBenefit still lacks the remote ICD-10-CM edition. US Core self-tylenol still distinguishes complete listed evidence from live version resolution. Details follow.

## Residual controlled differences by primary cause

Count each divergent instance once, by its main actionable cause. Additional rule or path differences are recorded in the same row. B includes absent remote content and engine behavior. Where a native replay differs too, attribution to a particular implementation remains provisional.

| Cases | Category and family | Guides, resources and evidence |
|---:|---|---|
| 6 | B · Missing external editions | CARIN EOB, US Core Condition, C-CDA Condition, IPA Condition, Plan-Net Practitioner and HealthcareService. Live R4 TerminologyCapabilities lists ICD-10-CM 2026-04-01, ICD-9-CM 2015, ICD-10 2019-covid-expanded and NUCC 26.1. None is a sequence-16 edition. CARIN now has an error at `ExplanationOfBenefit.diagnosis[0].diagnosisCodeableConcept.coding[0].system` for S06.0X1A. US Core reports unknown ICD-10-CM and unchecked coding at Z38.00. C-CDA reports ICD-9/10-CM misses including a combined coding warning, adds SCT_LATERALITY_MISSING on 113255004 and lacks Java’s category draft note. IPA adds a retired ICD-10 note and unknown-system warning on R21. For NUCC 101YP2500X and 207Q00000X Java requires a version, WASM cannot find the system. |
| 5 | B · Status and provenance of binding messages | IPS DiagnosticReport.status and mCODE Condition.category[0] emit MSG_DRAFT_SRC_STATUS where Java emits MSG_DRAFT. QI-Core MedicationRequest has the same distinction on status, plus a category draft note and SCT_MEDICATION_SUBSTANCE for 1336006. SDC Task lacks Java’s draft note at Task.code. IPA MedicationRequest adds draft dose-rate-type at both doseAndRate indices. Native Rust also emits the IPS source-status and QI substance notes. Native against live TX agrees with Java on SDC Task and IPA MedicationRequest, so those two need release/provider metadata tracing. |
| 2 | B · LOINC semantic advisories | IPA Observation adds OBSERVATION_LOINC_SCALE_DOC at valueQuantity for 8716-3. UV CGM Bundle adds OBSERVATION_LOINC_TIME_POINT at entry[3].resource.effectivePeriod for 106793-3. Both diagnostics also appear in the native Rust runs. The prior IPA Vital Signs binding delta disappears with the broader profile index. |
| 2 | B · Swiss metadata and Bundle semantics | CH AllergyIntolerance Patient adds CODESYSTEM_VERSION_NEEDED at maritalStatus.coding[0].version for ech-11-maritalstatus. Bundle adds MSG_DRAFT_SRC_STATUS and Terminology_TX_NoValid_2_CC on reaction certainty. The orphan Patient diagnostic is an error on both sides with Java at entry[7] and WASM at entry[6]. The audit preserves both indices. Native reproduces the Patient version warning and Bundle membership warning. |
| 1 | B · Missing CDC race and ethnicity provider | C-CDA Patient now resolves both US Core extensions. The two valueCoding.system checks warn about missing `urn:oid:2.16.840.1.113883.6.238`. Live TX advertises version 1.3, absent from the snapshot. Native with live TX returns All OK. |
| 1 | B · Historical RxNorm | US Core MedicationRequest, code 1187314. Java and connected native request 09022025 and warn UNKNOWN_CODESYSTEM_VERSION plus Terminology_TX_NoValid_2_CC. Only 03022026 is mounted. VSAC 0.24.0's complete 79,351-row Medication Clinical Drug expansion explicitly lists Tylenol PM Pill under 05052025. WASM accepts unversioned listed membership. This does not validate an explicit 09022025 pin. |
| 1 | A · Source packaging boundary | SDC ServiceRequest now reports TYPE_SPECIFIC_CHECKS_DT_CANONICAL_RESOLVE for questionnaire-sdc-profile-example-PHQ9. The source Questionnaire is under package/example/. The signed leaf builder indexes package/ and package/other/ only. This is a newly visible information difference. A future catalog could include a separate verified example dependency. Loading all example directories would change package identity, cost and collision semantics. |
| 1 | B · Undeclared external canonical | EU Base Condition adds Terminology_TX_ValueSet_NotFound at Condition.code for problems-uv-ips. The published manifest does not declare IPS. Connected native and Java only report the shared eHDSIIllnessandDisorder miss. There is no evidence for a specific authorized IPS version in this graph, so no ambient latest dependency was inserted. |
| 1 | A/B · Unresolved imported membership | Da Vinci CRD Patient. Java All OK versus WASM error Terminology_TX_Confirm_4a at `Patient.extension[0].extension[1].valueCoding`. Under the same CRD composition, a point probe for 2036-2 returned true in the included VSAC set ending 1.11.14914 (921/921 members), false in the exclusion ending 1.1.3 and false in Detailed Race 7.0.0. This repeats with and without a 1.2 coding pin. The missing CDC hierarchy alone does not explain that contradictory result. Native with live TX instead fails on ethnicity 2148-5 and vsacOpModifier. An experiment reusing point evidence in the imported membership check did not fix the parent and was discarded. Trace preparation of nested filters and imported versions before changing evaluator semantics. |

These 20 cases account for every controlled difference. All 20 also differ in the direct comparison. Of those, 17 show cache-id rejection, one shows example URL policy and two show neither. The remaining 44 direct differences resolve under controls. Of these, 29 show cache-id only, six example URL policy only, six both, and three only USPS warnings (CARIN Patient PA, C-CDA Practitioner MI and Organization MA). Java uses its default SCT module in the direct run. The controls change several settings together, so raw-to-control changes are not individually causal estimates.

## Build, verification and reproduction

Local `wasm-small` SHA-256 `8b6c668b71da4b73a414ef34f2017f10d4c92d914420db5f616f279b16d7bdca`. Decoded 16,277,637 bytes, Brotli-9 4,393,925 bytes. Five env imports (now_ms, read_at, sleep_us, random_fill, tz_offset), no WASI. All 32 tests passed across pack-trust (10), pack-compose (3), pack-builder (4) and wasm-runner (15), including signed registry, archival replay, sparse completeness and local canonical resolution. Nothing published.

From the repository root with the original JAR, local FHIR package cache and live sequence 16 available, use a fresh directory. The harness pins the live engine, verifies that the snapshot stays fixed, and stores input digests in cases.json. Moving sample feeds or remote TX state can change a future run. Preserve the directory for exact input and reference replay.

```bash
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
export AUDIT_DIR="$(mktemp -d)" JOBS=3
export VALIDATOR_JAR=/home/jmandel/hobby/ehi-to-fhir/tools/validator_cli.jar
cargo build --manifest-path crates/wasm-runner/Cargo.toml --target wasm32-unknown-unknown --profile wasm-small
export CANDIDATE="$PWD/crates/wasm-runner/target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm"
brotli -9 -f -k "$CANDIDATE"
node scripts/parity-vs-java.mjs --suite broad
```

Individual phases are prepare, java, control, before, after and report. Use `BASELINE_ONLY=1` with report for a baseline alone. The checked cases.json digest is `d213093fab6511812f85e3e6c86f3cb52df0de645ee285cacfc77d7d21d4bc32`. The generated diff.json includes full normalized unmatched lists, raw and controlled comparisons, lock hashes and runtime gaps. The matrix below uses errors including fatal / warnings / information. “Exact” compares each engine build with controlled Java.

| IG | Official sample | Raw Java | Controlled | before | after | Controlled exact |
|---|---|---|---|---|---|---|
| hl7.fhir.us.carin-bb#2.2.0 | Patient-Patient1 | 0/1/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.carin-bb#2.2.0 | Coverage-Coverage1 | 0/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.us.carin-bb#2.2.0 | ExplanationOfBenefit-BB-EOBProfessional1-nonfinancial | 2/3/0 | 0/1/0 | 0/2/0 | 1/1/0 | no → no |
| hl7.fhir.us.carin-bb#2.2.0 | Practitioner-Practitioner4 | 0/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.us.carin-bb#2.2.0 | Organization-Payer1 | 0/2/0 | 0/2/0 | 0/2/0 | 0/2/0 | yes → yes |
| hl7.fhir.us.qicore#7.0.2 | Patient-infant-example | 1/1/0 | 0/0/1 | 0/1/0 | 0/0/1 | no → yes |
| hl7.fhir.us.qicore#7.0.2 | Observation-example-nonpatient-hospital-bed | 3/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.qicore#7.0.2 | Condition-health-concern-example | 1/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.qicore#7.0.2 | MedicationRequest-negation-example | 2/1/2 | 0/0/2 | 0/0/4 | 0/0/4 | no → no |
| hl7.fhir.us.qicore#7.0.2 | DiagnosticReport-note-example | 4/1/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.core#8.0.1 | Patient-child-example | 3/5/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.core#8.0.1 | Observation-alcoholic-drinks-per-day | 1/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.core#8.0.1 | Condition-encounter-diagnosis-example2 | 1/0/1 | 0/0/1 | 0/1/0 | 0/2/0 | no → no |
| hl7.fhir.us.core#8.0.1 | MedicationRequest-self-tylenol | 3/3/0 | 0/3/0 | 0/1/0 | 0/1/0 | no → no |
| hl7.fhir.us.core#8.0.1 | DiagnosticReport-chest-xray-report | 4/1/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.au.core#2.0.0 | Patient-ronny-irvine | 0/2/2 | 0/2/2 | 1/2/2 | 0/2/2 | no → yes |
| hl7.fhir.au.core#2.0.0 | Observation-observation-masked | 0/2/1 | 0/2/1 | 2/2/1 | 0/2/1 | no → yes |
| hl7.fhir.au.core#2.0.0 | Condition-condition-masked | 0/2/0 | 0/2/0 | 0/2/0 | 0/2/0 | yes → yes |
| hl7.fhir.au.core#2.0.0 | MedicationRequest-simvastatin | 3/2/0 | 0/2/0 | 0/2/0 | 0/2/0 | yes → yes |
| hl7.fhir.au.core#2.0.0 | Immunization-zoster-notgiven | 1/2/1 | 1/2/1 | 1/2/1 | 1/2/1 | yes → yes |
| hl7.fhir.uv.ips#2.0.1 | Patient-eumfh-39-07 | 1/0/2 | 0/0/1 | 1/1/1 | 0/0/1 | no → yes |
| hl7.fhir.uv.ips#2.0.1 | Observation-pregnancy-edd-example | 1/1/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.ips#2.0.1 | Condition-eumfh-39-07-1 | 2/2/1 | 0/2/0 | 0/2/0 | 0/2/0 | yes → yes |
| hl7.fhir.uv.ips#2.0.1 | MedicationRequest-eumfh-39-07-1-request | 1/1/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.ips#2.0.1 | DiagnosticReport-hemoglobin | 1/0/2 | 0/0/2 | 0/0/2 | 0/0/2 | no → no |
| hl7.fhir.uv.sdc#4.0.0 | ServiceRequest-example | 1/0/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → no |
| hl7.fhir.uv.sdc#4.0.0 | QuestionnaireResponse-questionnaireresponse-sdc-profile-example | 4/1/5 | 0/1/1 | 0/1/0 | 0/1/1 | no → yes |
| hl7.fhir.uv.sdc#4.0.0 | Parameters-populatelink-response | 1/0/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.sdc#4.0.0 | Task-request-task-example | 1/0/3 | 1/0/3 | 1/0/2 | 1/0/2 | no → no |
| hl7.fhir.uv.sdc#4.0.0 | Questionnaire-questionnaire-sdc-profile-example-PHQ9-search | 2/1/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.genomics-reporting#3.0.0 | Observation-TxImp05 | 3/1/2 | 0/0/2 | 0/0/2 | 0/0/2 | yes → yes |
| hl7.fhir.uv.genomics-reporting#3.0.0 | DiagnosticReport-diagnosticreport-hla-glstring-r4 | 1/0/2 | 0/1/2 | 0/1/2 | 0/1/2 | no → yes |
| hl7.fhir.uv.genomics-reporting#3.0.0 | Procedure-PGXGenomicStudy | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.genomics-reporting#3.0.0 | DocumentReference-somaticVCFfile | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.genomics-reporting#3.0.0 | Task-PGxRecEx05 | 1/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.us.mcode#4.0.0 | Patient-gx-cancer-patient-adam-anyperson | 1/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.us.mcode#4.0.0 | Observation-body-surface-area-example | 1/3/0 | 1/2/1 | 1/2/1 | 1/2/1 | yes → yes |
| hl7.fhir.us.mcode#4.0.0 | Condition-primary-cancer-condition-brian-l | 1/1/1 | 0/0/1 | 0/0/1 | 0/0/1 | no → no |
| hl7.fhir.us.mcode#4.0.0 | MedicationRequest-cancer-related-medication-request-cisplatin-stopped | 4/3/1 | 0/2/0 | 1/1/0 | 0/2/0 | no → yes |
| hl7.fhir.us.mcode#4.0.0 | DiagnosticReport-genomics-report-john-anyperson | 1/0/2 | 0/0/2 | 0/0/2 | 0/0/2 | yes → yes |
| hl7.fhir.us.ccda#2.0.0 | Condition-CF-problem | 1/1/1 | 0/2/1 | 1/4/1 | 0/7/1 | no → no |
| hl7.fhir.us.ccda#2.0.0 | Practitioner-ccda-practitioner-example | 0/1/0 | 0/0/1 | 0/1/0 | 0/0/1 | no → yes |
| hl7.fhir.us.ccda#2.0.0 | Organization-organization-1 | 0/1/0 | 0/0/1 | 0/1/0 | 0/0/1 | no → yes |
| hl7.fhir.us.ccda#2.0.0 | PractitionerRole-ccda-practitionerrole-example | 0/0/1 | 0/0/1 | 0/1/0 | 0/0/1 | no → yes |
| hl7.fhir.us.ccda#2.0.0 | Patient-CF-patient | 3/2/0 | 0/0/1 | 2/0/2 | 0/2/0 | no → no |
| hl7.fhir.eu.laboratory#2.1.0 | Patient-Patient-animal-example | 2/0/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.eu.laboratory#2.1.0 | Observation-obs-aerobic-culture | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.eu.laboratory#2.1.0 | DiagnosticReport-dr-lab-example | 2/0/4 | 0/0/2 | 0/0/2 | 0/0/2 | yes → yes |
| hl7.fhir.eu.laboratory#2.1.0 | ServiceRequest-srv-request-example | 2/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.eu.laboratory#2.1.0 | Specimen-Specimen-animal-example | 1/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.davinci-pdex-plan-net#1.2.0 | Practitioner-Counselor | 4/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | no → no |
| hl7.fhir.us.davinci-pdex-plan-net#1.2.0 | Organization-AcmeofCTStdNet | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.davinci-pdex-plan-net#1.2.0 | OrganizationAffiliation-ConnHIEAffil | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.davinci-pdex-plan-net#1.2.0 | HealthcareService-HansSoloService | 2/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | no → no |
| hl7.fhir.us.davinci-pdex-plan-net#1.2.0 | Endpoint-AcmeOfCTPortalEndpoint | 0/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.us.davinci-crd#2.2.1 | Patient-example | 1/0/0 | 0/0/1 | 1/0/0 | 1/0/0 | no → no |
| hl7.fhir.us.davinci-crd#2.2.1 | MedicationRequest-annotated-example | 4/2/1 | 0/1/1 | 0/1/1 | 0/1/1 | yes → yes |
| hl7.fhir.us.davinci-crd#2.2.1 | Coverage-example | 1/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.us.davinci-crd#2.2.1 | Encounter-example | 7/0/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.us.davinci-crd#2.2.1 | ServiceRequest-example | 8/6/0 | 6/6/0 | 6/6/0 | 6/6/0 | yes → yes |
| hl7.fhir.uv.ipa#1.1.0 | Patient-PatientExample1 | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.ipa#1.1.0 | Observation-VitalSignsExample1 | 2/2/1 | 1/1/1 | 1/1/1 | 1/2/1 | no → no |
| hl7.fhir.uv.ipa#1.1.0 | Condition-EncounterExample1 | 1/0/0 | 0/0/1 | 0/1/1 | 0/1/1 | no → no |
| hl7.fhir.uv.ipa#1.1.0 | MedicationRequest-MedRecExample1 | 1/2/0 | 0/0/1 | 0/0/2 | 0/0/2 | no → no |
| hl7.fhir.uv.ipa#1.1.0 | Immunization-ImmExample1 | 2/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| ch.fhir.ig.ch-allergyintolerance#3.0.1 | Condition-CH-AllergyIntolerance-Condition-Usecase-3 | 2/2/1 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| ch.fhir.ig.ch-allergyintolerance#3.0.1 | AllergyIntolerance-ExAllergy | 1/1/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| ch.fhir.ig.ch-allergyintolerance#3.0.1 | Composition-ch-allergyintolerance-composition-example | 3/2/1 | 1/0/2 | 1/0/2 | 1/0/2 | yes → yes |
| ch.fhir.ig.ch-allergyintolerance#3.0.1 | Bundle-ch-allergyintolerance-document-example | 8/1/3 | 3/1/4 | 3/2/5 | 3/2/5 | no → no |
| ch.fhir.ig.ch-allergyintolerance#3.0.1 | Patient-ElisabethBroennimannByBFH | 0/0/1 | 0/0/1 | 0/1/0 | 0/1/0 | no → no |
| hl7.fhir.eu.base#2.0.1 | Patient-patient-eu-core-example | 0/0/1 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.eu.base#2.0.1 | Observation-763f7902-8103-4d10-8bd1-546a726d43ee | 2/1/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.eu.base#2.0.1 | Condition-condition-eu-core-example | 3/1/2 | 0/1/0 | 0/2/0 | 0/2/0 | no → no |
| hl7.fhir.eu.base#2.0.1 | MedicationRequest-400C-prescription-cefuroxime-singleline | 5/4/1 | 0/1/1 | 0/1/1 | 0/1/1 | yes → yes |
| hl7.fhir.eu.base#2.0.1 | DiagnosticReport-5679723c-4fae-4ba7-9f09-5438a827bfda | 3/0/0 | 0/0/1 | 0/0/1 | 0/0/1 | yes → yes |
| hl7.fhir.uv.cgm#1.0.0 | Patient-patientExample | 1/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.uv.cgm#1.0.0 | Observation-cgmSummaryGMIExample | 1/3/0 | 0/2/0 | 0/2/0 | 0/2/0 | yes → yes |
| hl7.fhir.uv.cgm#1.0.0 | DiagnosticReport-cgmSummaryPDFExample | 3/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.uv.cgm#1.0.0 | ServiceRequest-cgmDataSubmissionOneTimeOrder30DayExample | 0/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | yes → yes |
| hl7.fhir.uv.cgm#1.0.0 | Bundle-cgmDataSubmissionBundle | 16/28/7 | 0/17/0 | 0/17/1 | 0/17/1 | no → no |
