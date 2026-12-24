# Java parity audit · 24 December 2026

**20 examples, eight guide families, nine releases.** Sequence 15 at e275519 was compared with a local candidate against the same immutable snapshot. Three composition defects were confirmed and fixed. Two WASM-only missing-definition cases fell to zero. Neither build reported a runtime coverage gap on these inputs. The AU vaccine example still has unavailable terminology on both sides.

| Comparison | Live | Candidate |
|---|---:|---:|
| Same pass/fail as requested direct Java command | 10/20 | 9/20 |
| Same pass/fail after isolating transport and settings | 19/20 | 20/20 |
| Same normalized issue multiset under those controls | 10/20 | 16/20 |

The direct result worsens because QI-Core previously failed for an unresolved profile while Java failed for a rejected HTTP parameter. Once those independent failures are removed both report one binding warning. **Do not interpret 20/20 as identical output or parity with the default Java CLI.**

## Case results

E/W/I counts include fatal in errors and retain the “All OK” information issue. Java is the unmodified JAR with the requested flags. Control uses the diagnostic reruns below, retaining direct Java when no control was needed. Pack Δ counts remaining confirmed composition defects. The other differences are described below.

| Case | IG | Java E/W/I | WASM before | WASM after | Control | Pack Δ | Notes |
|---|---|---:|---:|---:|---:|---:|---|
| condition-valid | hl7.fhir.us.core#8.0.1 | 1/1/1 | 0/1/0 | 0/1/0 | 0/1/0 | 0 | SNOMED US 22298006. TX control. |
| lab | hl7.fhir.us.core#8.0.1 | 1/4/0 | 0/2/1 | 0/2/0 | 0/2/0 | 0 | LOINC 718-7. Removed stale draft note. |
| au-patient | hl7.fhir.au.core#2.0.0 | 33/1/1 | 0/1/1 | 0/1/1 | 0/1/1 | 0 | Example URL policy triggered Java identifier slice errors. |
| ips | hl7.fhir.uv.ips#2.0.0 | 11/5/9 | 0/5/2 | 0/5/1 | 0/5/1 | 0 | Document with LOINC, SNOMED and RxNorm. Policy resolves slice cascade. |
| cancer-patient | hl7.fhir.us.mcode#4.0.0 | 1/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | 0 | Example URL policy. |
| sdc3 | hl7.fhir.uv.sdc#3.0.0 | 0/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | 0 | Contained Questionnaire, v2-0136 Y. |
| sdc3-v3 | hl7.fhir.uv.sdc#3.0.0 | 0/1/0 | 0/1/2 | 0/1/0 | 0/1/0 | 0 | THO-only nopt and v3 AMB. Both extra notes gone. |
| sdc4 | hl7.fhir.uv.sdc#4.0.0 | 0/1/0 | 0/1/0 | 0/1/0 | 0/1/0 | 0 | Contained Questionnaire, v2-0136 Y. |
| sdc4-v3 | hl7.fhir.uv.sdc#4.0.0 | 0/1/0 | 0/1/1 | 0/1/0 | 0/1/0 | 0 | Declared THO. Draft note gone. |
| bad-code | hl7.fhir.uv.sdc#3.0.0 | 2/1/0 | 2/1/0 | 2/1/0 | 2/1/0 | 0 | Negative. Two unknown-code errors. |
| no-status | hl7.fhir.us.core#8.0.1 | 2/4/0 | 1/2/1 | 1/2/0 | 1/2/0 | 0 | Negative. Required Observation.status. |
| no-name | hl7.fhir.us.core#8.0.1 | 2/1/0 | 1/1/0 | 1/1/0 | 1/1/0 | 0 | Negative. Required Patient.name. |
| Patient-child-example | hl7.fhir.us.core#8.0.1 | 3/5/0 | 0/0/1 | 0/0/1 | 0/0/1 | 0 | Official. TX and URL controls. |
| MedicationRequest-self-tylenol | hl7.fhir.us.core#8.0.1 | 3/3/0 | 0/1/0 | 0/1/0 | 0/3/0 | 0 | Official. Historical RxNorm evidence differs. |
| Immunization-zoster-notgiven | hl7.fhir.au.core#2.0.0 | 1/2/1 | 1/2/1 | 1/2/1 | 1/2/1 | 0 | Official. Both reject the Australian code. |
| Patient-Patient1 | hl7.fhir.us.carin-bb#2.2.0 | 0/1/0 | 0/1/0 | 0/0/1 | 0/1/0 | 0 | Official. USPS PA warning differs. |
| ExplanationOfBenefit-BB-EOBProfessional1-nonfinancial | hl7.fhir.us.carin-bb#2.2.0 | 2/3/0 | 0/2/0 | 0/2/0 | 0/1/0 | 0 | Official professional claims EOB. Fragment warning. |
| Condition-health-concern-example | hl7.fhir.us.qicore#7.0.2 | 1/1/1 | 1/1/0 | 0/1/0 | 0/1/0 | 0 | Official. Restored assertedDate extension. |
| Observation-TxImp05 | hl7.fhir.uv.genomics-reporting#3.0.0 | 3/1/2 | 0/0/2 | 0/0/2 | 0/0/2 | 0 | Official. Both note the source-less binding. |
| DiagnosticReport-diagnosticreport-hla-glstring-r4 | hl7.fhir.uv.genomics-reporting#3.0.0 | 1/0/2 | 0/1/2 | 0/1/2 | 0/1/2 | 0 | Official. HGNC fragment vs unavailable. |

## A · Composition fixes

All three changes are in `crates/pack-compose/src/resolve.rs`. Native composition and the WASM runner use the same resolver.

1. **Ambient terminology.** SDC 3 declares core and examples only. Java loads `hl7.terminology.r4#6.2.0` at R4 startup. Once explicit dependency traversal finishes, a closure containing R4 core 4.0.1 and no declared THO can now use that exact signed package when available. It is a non-root, with ordinary graph and descriptor checks. No invented dependency edge or blanket selection of THO resources. This adds a graph fetch and a slot for affected guides. A snapshot lacking that package still works with its original closure.
2. **Version precedence.** For unversioned THO CodeSystem names, prefer a complete THO definition to R4 core's historical copy. Preserve explicit pins and root overrides. Apply the rule in graph traversal, route projection and the ad-hoc directory. SDC 3 and 4 now accept `v3-ActCode#AMB` without the draft warning. The lab, missing-status and IPS examples lose similar stale notes. CARIN Patient loses a v2-0203 version mismatch. A regression test selects both versions and checks that a fragment cannot displace a complete system.
3. **StructureDefinition closure.** QI-Core 7.0.2 refers to `condition-assertedDate|5.2.0-ballot` but depends on extensions 5.2.0. On an exact miss, retain the published row with the same numeric triple and traverse its dependencies. Let the validator registry apply its version rules. No fictional ballot route or relaxation of terminology pins. Five ballot-edge gaps disappeared, including two assertedDate references. A different numeric triple remains unresolved.

## B · Reference behavior and remaining differences

The JAR sent a retired `cache-id` Parameters field. Direct runs recorded 29 associated issues in 11 cases. A loopback control forwarded requests to the same tx.fhir.me/r4 endpoint after removing just that field, with isolated Java temporary directories. It did not emulate session state. The raw results above remain unchanged. For five cases with Java example-URL errors the additional control enabled `-allow-example-urls true`, matching the demo runner. This alone cleared the AU Patient slicing cascade after transport alignment. For MedicationRequest, Java's international SNOMED default conflicted with an explicit US module. A separate Java `-sct us` control cleared that error. A WASM international-only probe produced four warnings, including missing US module coverage.

Four issue-level differences remain under these controls. These are the observed diagnostic differences and likely causes. The audit did not prove native engine equivalence for every underlying lookup.

- **US Core MedicationRequest.** Java reports an unavailable RxNorm 09022025 and a clinical drug binding warning. The registry offers 03022026. A separate live CLI lookup for 1187314 in Medication Clinical Drug 20240606 returned listed membership true with historical evidence 05052025. Membership does not certify code existence in the different Java-requested edition.
- **CARIN Patient.** Java cannot infer a system for the unqualified state PA in US Core USPS 7.0.0. WASM reports All OK. The prior WASM warning concerned v2-0203, unrelated to the state.
- **CARIN EOB.** Both flag IdentifierType. WASM adds a warning about S06.0X1A in a fragment of ICD-10-CM 2.0.1. No complete ICD-10-CM edition was available.
- **Genomics DiagnosticReport.** Both warn about HGNC. WASM identifies a fragment for HGNC:588. Java says the system definition is unavailable. Another coding satisfies the binding.

Australia's AMT and AIR vaccine ValueSets were missing on both sides. Both rejected 830851000168105 under International 20250201. This is not evidence about validity in SNOMED CT-AU. The coverage flag alone cannot detect missing-definition messages. The harness checks both.

## Reproduction

Run from the repository root. Use a fresh directory for each matrix. The harness writes case hashes, raw outcomes, stderr logs, `diff.json` and `matrix.md`. It compares issue multisets by severity, normalized first expression or location and message ID or issue class. It strips embedded resource comments and normalizes choice syntax, preserving array indices and duplicate counts. It flags missing definitions, runtime gaps and verdict flips separately. Static lock gaps are diagnostic context.

```sh
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
cargo build --manifest-path crates/wasm-runner/Cargo.toml --target wasm32-unknown-unknown --profile wasm-small
export CANDIDATE=crates/wasm-runner/target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm
export VALIDATOR_JAR=/home/jmandel/hobby/ehi-to-fhir/tools/validator_cli.jar
export AUDIT_DIR="$(mktemp -d)"
node scripts/parity-vs-java.mjs all
```

Java 6.9.10 on OpenJDK 17 used `-version 4.0.1 -ig <id>#<version> -profile <canonical> -tx https://tx.fhir.me/r4`. The CLI used Range reads against https://packs.fhir.me and eight official samples from its samples directory. The other cases use the demo resources and explicit mutations. Both WASM passes requested ten provider families, including LOINC 2.83 and RxNorm 03022026. US guides used SNOMED US 20250901, others International 20250201. Java service defaults and imported dependencies can differ even when the same provider is available.

The candidate uses an ephemeral local test head binding its engine hash to the baseline snapshot. The production snapshot signature, descriptors and verified reads remain in force. Only the test child process receives the new head and trust file. Neither is a release artifact. Production pins are unchanged. Recompose with the new engine when issuing new locks, keeping existing locks paired with their original engine.

- JAR SHA-256 `176e814c62e72820c4bdbbe0ad6998dcda038d7af32ad902aba97a4d58b9473c`
- Snapshot SHA-256 `1637494c9056a8488417294471b4dc507f145d971816452e6392af43fd055009`
- Live engine SHA-256 `68e455e4736f15b6e3afa14a47db9b728570b1153ab0ef3512b530c3572c128e`
- Candidate SHA-256 `1768bf9583e7a604bb7ed82c6cbcca161538a04e779a342b5fd77d6299715e2c`
- Candidate 16,272,080 bytes decoded, 4,393,053 bytes Brotli-9. ABI 2 with five env imports and no WASI.
- Rust tests passed across pack-trust (10), pack-compose (3), pack-builder (4) and wasm-runner (12).
