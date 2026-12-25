# Not implemented

What tx.fhir.org and the JS FHIRsmith server do that this server does not. Each entry says how we know.
Current baseline counts are in [STATUS.md](../STATUS.md) and [docs/evaluating.md](evaluating.md); nothing here is counted separately.

Evidence used below:

- **Gate & differential suites**: gate runs (`tools/gate/gate.sh`) against the JS FHIRsmith `sqlite-v2` oracle and the official HL7 `tx-ecosystem` suite, plus R3/R4/R5 JSON+XML differential fuzzing (`crates/tx-fuzz`).
- **JS source**: files in the JS FHIRsmith checkout (`sqlite-v2-format-round2` / upstream `main`).

## Wire formats and FHIR versions

FHIR R3 (`/r3`, `/tx/r3`), R4 (`/r4`, `/tx/r4`), R5 (`/r5`, `/tx/r5`), and R6 (`/r6`, `/tx/r6`, `fhirVersion` `6.0.0-ballot3`) endpoints with both FHIR JSON and FHIR XML (`application/fhir+xml`, `application/xml+fhir`, `application/xml`, `_format=xml`, `Accept` `q=` negotiation) are implemented (`src/xml.rs`, `src/release.rs`, `tests/xml_wire.rs`, `tests/stu3_r3.rs`, `tests/r6_features.rs`).

| Missing | How we know |
|---|---|
| RDF / Turtle serialization | Only FHIR JSON and FHIR XML are negotiated; `application/fhir+turtle` is not implemented. |

## Operations

| Missing | How we know |
|---|---|
| `$closure`: FHIRsmith's shared (cluster) mode, the home page tiles | `$closure` itself is served when the manifest turns it on (`closure.enabled`, [DEPLOYMENT.md](../DEPLOYMENT.md#closure); off by default it answers 501 as FHIRsmith does without `modules.tx.closure`), including localized `CLOSURE_*` error messages (`en`, `tl`). Not built: `server.cluster.sharedClosure`, where several FHIRsmith processes answer `$closure` on one database (`closure-store.js` `shared`: writes checked against the version read, retried, `writeRetries`); this server is one process, and two processes must not share a closure database. FHIRsmith's home page shows the closure totals as tiles; this server has no home page and gives the same numbers at `GET /metrics/closure`. A SNOMED CT code written with spaces or leading zeros (`" 73211009"`) is an unknown code here, as in every other operation of this server; FHIRsmith reads it as the concept id (`sqlite-v2` `snomed.js` `normaliseCode`). |

## Code systems

| Missing | How we know |
|---|---|
| ICD-11 | Nothing known. Suite: `icd-11` 134 of 134 and `icf` 70 of 70 pass. Expression displays are English in both servers (`$lookup` of `1A00&XN8P1` with `displayLanguage` fr and es matches upstream main). |
| OMOP, beyond the CI subset | Served from a converted edition (`tx-import convert omop`, rules in `src/edition/omop.rs`): suite `omop` passes on the CI subset `omop_v20250227.db` (189 concepts), the only OMOP file on this machine. Not reproduced: the extra `designation` parameter with a `code` part that `cs-omop.js` `extendLookup` adds for each synonym (the subset has no synonym whose language concept is in the file, so no answer shows it). A full OMOP release has not been converted or compared. |
| HGVS: the failure text | The server asks the validator FHIRsmith asks (`clinicaltables.nlm.nih.gov`) when the manifest names none, and reads its answers as `tx/cs/cs-hgvs.js` does; a failed request is a 500 `Error validating HGVS code: ...` in both, but the words after the prefix are each runtime's own (Node's `connect ECONNREFUSED ...` against this server's `Connection refused (os error 111)`). `hgvs_validation_url: null` turns validation off (503), which FHIRsmith cannot do. |
| Remote providers | Remote virtual ecosystem providers (`src/ecosystem.rs`, matching `ecosystem-resolver.js` + `cs-virtual.js`) are implemented and opt-in via manifest `ecosystem:` (or `ECOSYSTEM_REGISTRY_URL`), passing 12/12 on the official `ecosystem` suite on R4 and R5 (`tests/ecosystem_virtual.rs`, `tests/ecosystem_security_fuzz.rs`). Open Concept Lab (OCL) remote provider (`src/ocl.rs`) is implemented and opt-in via manifest `ocl:` (`tests/ocl_provider.rs`). Not served: live VSAC sync (`vs-vsac.js`; intentionally offline/instant-swap via `tools/vsac_snapshot.py` + `tools/import_vsac.py` + `SIGHUP`), and downloading the IANA media type registry on startup (the server reads the pinned manifest file; `tools/refresh_media_types.py` makes a new pinned copy). |
| SNOMED ECL: rows that are not concepts; description module/time on older editions | ECL 2.2 is parsed and compiled in full ([docs/ecl.md](ecl.md)). Refused with `UNSUPPORTED_ECL`, as FHIRsmith refuses them: reference set field selections of more than one field, of all fields or of a field that holds no concepts (`^ [mapTarget] R`: rows, which a value set cannot hold), and members of a reference set of descriptions. `{{ D moduleId = ... }}` and `{{ D effectiveTime ... }}` are supported when the edition contains `descModuleId` / `descEffectiveTime` (written by `tx-import convert snomed` from `.cache` v16–v21), and refused with `UNSUPPORTED_ECL` on older edition files lacking those properties. |

## VCL

| Missing | How we know |
|---|---|
| None known | All VCL grammar constructs — including R6 nested filters (`compose.include.filter.filter`, vsd-13), the R6 `property-value-of` / `of` operator (`v.p`, written as `property-value-of`, `=` with the R6 `_op` extension, or bare `of` in VCL), and set-valued property `in` / `not-in` (`p ^ http://vs`, `p ^ {filters}`, `p ~^ …`) — compile and evaluate in `$expand` and `$validate-code` across FHIR `CodeSystem` resources, supplements, and native `tx-terminology/1` editions ([docs/vcl.md](vcl.md), `tests/vcl_expand.rs`, `tests/r6_features.rs`, `tests/data/vcl-tests.json`). Standard compose limits apply (100-level nesting, cycle detection, `IMPORT_LIMIT` of 100,000 concepts for nested ValueSet expansions, and non-enumerable source systems). |

## Behaviour of tx.fhir.org that the suite tests and this server fails

| Missing | How we know |
|---|---|
| Answering for code systems held by other ecosystem servers (offline gate default) | Remote virtual ecosystem providers (`src/ecosystem.rs`) are implemented and pass 12/12 on the official `ecosystem` suite on R4 and R5 when configured (`ecosystem.registry_url` / `ECOSYSTEM_REGISTRY_URL`). The default offline gate manifest keeps ecosystem delegation disabled for network determinism, so the 6 Estonian `ecosystem/*` cases fail in offline gate runs. |
| Cases in `bugs` | Official suite: 2 fail on each release: `cpt-100` (CPT expansion content: other codes at the same positions; the JS server fails it at the same row on the same CPT file) and `sct-ver` (the list of valid SNOMED CT versions in the message: this manifest loads a different set of SNOMED CT editions than tx.fhir.org's 9). |

## Replay

On the gate Publisher replay against the current JS FHIRsmith `sqlite-v2` oracle ([STATUS.md](../STATUS.md), [docs/evaluating.md](evaluating.md)), all functional differences from JS are resolved (including SNOMED CT English dialects and display reference sets, which had 14 diffs in the older `status-85` run). The remaining 43 R4 and 3 R5 differences are 40 R4 / 3 R5 `metadata` (server identity and capability fields) calls and 3 R4 `ValueSet/$expand` `OperationOutcome` responses where JS includes timing `diagnostics` and this server omits them.
