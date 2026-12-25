# Failure triage for FHIRsmith aad63954

On 13 December 2026 I compared JS `aad63954` with the Rust `server-choices` release binary from the [sync run](sync-aad63954.md). The suite evidence covers R4 and R5 at HL7/fhir-tx-ecosystem-ig `7c7c7fd9`. The follow-up HTTP probes used R5, localhost and offline data. The [local run](../../../.agent-scratch/fhirsmith-next/runs/triage-aad63954/) contains the probes, inputs and responses. No service or suite expectations were changed.

## 1. A versioned exclusion disagrees with JS's own expansion

Both supplied CodeSystem versions contain codes `a` and `b`. Include both versions and exclude `a` only from 0.9.0. Both servers expand to `a@1.0.0`, `b@1.0.0`, `b@0.9.0`. For the identical ValueSet and code `a` explicitly tagged 1.0.0, JS returns false with “is not in the value set”. Rust returns true. This works as a standalone reproducer without SNOMED, external servers or licenses.

Post the [expand request](../../../.agent-scratch/fhirsmith-next/runs/triage-aad63954/expand/js/dual-default-code-expand-request.json) and [validation request](../../../.agent-scratch/fhirsmith-next/runs/triage-aad63954/expand/js/dual-default-code-validate-code-request.json) to the R5 ValueSet endpoints. Each includes its own two CodeSystems.

The matrix varied which versions are included, whether the exclude lists a code or uses `concept = a`, and the `versionsMatch` setting. Both ways of specifying the exclude yielded identical results. Each cell says whether the expansion contains the exact coding being validated. Both engines produced the same membership in expansion.

| Include | Default | versionsMatch true | versionsMatch false |
| --- | --- | --- | --- |
| Unversioned | yes | no | yes |
| Explicitly 1.0.0 | no | no | yes |
| Both versions | yes | no | yes |

Rust validation agreed in 18/18. JS validation returned false in every case, contradicting its own expansion in 10/18, including four cases with no extra option. These are controlled variants of one defect. The default dual-version case is the strongest upstream report because it requires no assumption about support for an expansion parameter on validation.

JS [expand.js](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/workers/expand.js#L3371-L3389) treats disjoint, explicitly versioned includes and excludes specially and otherwise uses version-aware keys when doing versioned expansion. [validate.js](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/workers/validate.js#L992-L1012) resolves each exclusion before checking applicability and checks the code against the exclusion's version. The include loop has a version guard that the exclude loop lacks. Align the applicability decision across operations before looking up the exclusion. Preserve the disjoint-version special case and unversioned exclusions.

**Swiss case.** The official Swiss code 46635009 passes on both servers with both includes intact and only the Swiss excludes. Adding either the Estonian code exclude or the Estonian filter exclude alone causes JS to return 422 naming the missing Estonian version. Rust still returns true. Adding a Swiss exclusion for the code returns false on both. The mixed CodeableConcept case with a Swiss member also returns 422 in JS for the same missing version. This explains why only looking at the total number of failing tests understates the difference.

**Rust caveat.** JS deliberately tests refusal for a missing exclusion version in [exclude-unknown-system.test.js](https://github.com/jmandel/FHIRsmith/blob/aad63954/tests/tx/exclude-unknown-system.test.js). I reproduced its simple unversioned include, version 1.0.0 installed, 9.9.9 missing, code `a` submitted and `b` excluded. JS returns 422 and Rust returns true. Rust also returns true if the exclusion explicitly lists `a`. In [membership.rs](../../src/engine/compose/membership.rs#L241-L282) a mismatched version can return false before the unresolved-provider error at [accepts_local](../../src/engine/compose/membership.rs#L582-L602). Explicitly naming 1.0.0 in the sole include instead makes both engines return 422. This is a real parity gap and a potential false positive when the missing version matters. Decide how to handle an unversioned include in this case. A blanket refusal would break the Swiss case.

## 2. Malformed SNOMED values reach different JS checks

The test edition was `xsct/31000003106/version/20250909`. The malformed operand was `abc`. The JS server used its default warning mode.

| Filter | JS expansion | JS validation |
| --- | --- | --- |
| `concept` with `=`, `is-a`, or `is-not-a` | 200, empty plus unknown-code warning | 200, false |
| `moduleId =` or `363698007 =` | 422 VALUESET_BAD_FILTER_VALUE_CODE | 422 FILTER_NOT_UNDERSTOOD |
| Concrete `1142135004 =` | 200, empty | 200, false |

Rust gives 422 VALUESET_BAD_FILTER_VALUE_CODE for the first two rows and agrees on the concrete control. JS [expand.js](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/workers/expand.js#L714-L735) checks for unknown codes before compilation. [snomed.js](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/sqlite-v2/snomed.js#L609-L618) only names module and attribute values for that check if they already look like SCTIDs. Validation [bypasses support checks](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/workers/validate.js#L592-L599) for selected operators or unknown codes. The provider's [doesFilter](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/sqlite-v2/provider.js#L1017-L1030) preserves the language-refset exception but converts bad concept ids to false.

Check operand syntax before unknown-code policy, preserving concrete literals. Propagate the typed bad-id error through validation. Keep syntactically valid unknown SCTIDs in the existing warning/strict policy.

## 3. The eight shared failures on each release

* **Six ecosystem cases.** All six Rust responses name missing Estonian edition 11000181102. The manifest has no local Estonian edition and no remote ecosystem configured. JS also lacks this edition. One mixed JS case aborts on the Estonian exclude as described above. The runs do not establish how either implementation behaves with Estonia available. Rerun with a controlled Estonian provider and retain the offline failure checks.
* **CPT.** All four actual first pages are identical by code to the first 100 rows in the local CPT 2023 source ordered by rowid. The first 96 agree with the fixture. Positions 97–100 are 99424–99427 locally and 99429, 99441, 99442, 99443 in the fixture. Those expected codes occur at local positions 101, 104, 105, 106. The total is 11,064 on both sides. [JS](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/cs/cs-cpt.js#L697-L708) issues an unordered SELECT that SQLite currently executes by table scan. [Rust](../../crates/tx-import/src/importers/cpt.rs#L113-L122) preserves rowid order. Compare the fixture producer's source and ordering before changing paging. The shared version label and count cannot establish identical source ordering.
* **SNOMED version diagnostic.** Both engines reject 2017-09 correctly and both list exactly the 22 installed versions. The [runner](../../tools/ecosystem_official.py#L175) defaults to the suite's tx.fhir.org external messages. Its `bugs/validate-sct-ver-response.json` entry lists eight versions, all present locally. The message prefix matches. Keep a separate inventory-aware check alongside the unchanged official result.

## 4. UCUM canonical mass

With the R5 common-units resource and no override, Rust and JS return the same 38 codes in the same order. Changing only Rust's `ucum_common_enumeration` to the [STU3 inventory](../../state/ucum-common-stu3.json) returns the 68 expected codes as a set. The sets overlap on 36 codes, with 32 fixture-only and two R5-only codes (`ag`, `/100.g`). JS [binds the resolved common units](https://github.com/jmandel/FHIRsmith/blob/aad63954/tx/library.js#L1713-L1718). Rust [can pin the candidate list separately](../../src/catalog/load.rs#L463-L480). This isolates the observed difference to enumeration inputs. It gives no evidence of a canonical arithmetic defect. Keep both a matched-input comparison and a suite-compatibility run.
