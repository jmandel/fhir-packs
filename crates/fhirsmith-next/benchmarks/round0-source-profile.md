# Current-source Round 0 catalog

Use the current NLM API package when measuring Rust against the published Round 0 request pools. The Rust server loads it as an ordinary FHIR package. The benchmark profile also pins an independently published, complete CDC Race and Ethnicity CodeSystem. All source files stay outside Git. [Profile builder](../tools/measure/round0_catalog.py) · [NLM adapter](../tools/import_vsac.py)

| CodeSystem | Required business version | Serving policy |
|---|---|---|
| Source of Payment Typology (SOPT) | 9.2 | Require the complete NLM source |
| CDC NHSN pathogen codes | 2023-04 | Require the complete NLM source |
| Healthcare Service Location Codes (HSLOC) | 2022 | Require the complete NLM source |
| CDC Race and Ethnicity (CDCREC) | 1.4 | Preserve the NLM publication's actual FHIR content mode |
| CDCREC | 1.3 | Install the complete resource from `fhir.tx.support#1.0.0` and verify its SHA-256 |

The manifest selects CDCREC 1.4 for unversioned operations when the NLM resource is complete. With a partial 1.4 publication it explicitly defaults to the complete 1.3 edition. Both exact versions remain addressable. The source-backed checks use the selected edition's hierarchy to evaluate the two race ValueSets, whose 20240606 definitions leave the CodeSystem version open. [Pinned CDCREC 1.3 extraction command](../DEPLOYMENT.md)

## Prepare a profile

Run this from the repository root. `BASE_MANIFEST` supplies the edition files and remaining FHIR packages. `ROUND0_POOLS` points to the upstream `k6/pools` directory. `VSAC_API_KEY` can come from the environment or the ignored repository `.env`. The builder requests all ten published EX04 canonicals, the two race ValueSets, and the canonicals represented in an existing `local.nlm.vsac` base package. Use `--extra-valuesets FILE` for additional workload canonicals. A narrower catalog can affect FS01 search hits and should be identified when sharing results.

```sh
run_dir="$(realpath ../.agent-scratch)/fhirsmith-next/runs/round0-current"
python tools/measure/round0_catalog.py \
  --base-manifest "$BASE_MANIFEST" --pools "$ROUND0_POOLS" \
  --fetch "$run_dir/packages" --output "$run_dir/profile.json"
```

The API adapter also resolves referenced CodeSystems. Each immutable snapshot has a sibling `<snapshot>-receipt.json` under the package directory. The default fetch includes available ValueSet business history. `--current-only` requests current ValueSets alone. Both forms require that the two pinned race controls are present. To use an existing receipt instead of fetching, supply `--receipt "$NLM_RECEIPT"`. The adapter records each included system's version, content mode and number of supplied concepts. Keep the receipt and manifest with the results.

## Run the gated matrix

Pass the receipt to the existing matrix command. This installs the selected package, then starts a separate server using the candidate binary and the generated deployment manifest. It issues every published LK03 lookup and the dependency controls through the normal R4 HTTP endpoint. The run stops before scoring if verification fails. The timed server starts separately. The preflight ledger records the measured endpoint, binary, pool and manifest hashes, all per-wire checks and the expected and returned expansion cardinalities.

```sh
python tools/measure/run_matrix.py \
  --work "$run_dir/matrix" --manifest "$BASE_MANIFEST" \
  --current-vsac-receipt "$NLM_RECEIPT" --rust-binary "$RUST_BINARY" \
  --pools "published=$ROUND0_POOLS" --servers rust-off
```

Use `--phase preflight` for coverage only. A historical matrix run can still use its original manifest. The isolated EX04 microbenchmark accepts `--vsac-receipt` for adapter-generated filenames or `--package` for an explicitly selected historical catalog. [Matrix runner](../tools/measure/run_matrix.py) · [Source-backed HTTP checks](../tools/measure/check_round0_catalog.py) · [EX04 microbenchmark](../tools/benchmark_vsac_index.py)

## Acceptance on November 19, 2026

The mixed package was generated from 85 NLM API ValueSets and four previously captured NLM CodeSystem reads. Fresh requests to the NLM endpoint timed out during this acceptance run. SOPT supplied 167 concepts, NHSN 658 and HSLOC 225. CDCREC 1.4 declared a fragment with one supplied code and a source-reported count of 1,324. The complete 1.3 file came from the published support package. [NLM input provenance](../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/inputs.json) · [Generated package receipt](../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/receipt.json)

| Checked behavior on the normal server | Result |
|---|---|
| Published LK03 package lookups | 279/279 returned the requested system, code and business version with a source-attested display, including all 40 previously missing queries |
| Race Value Set, version 20240606 | All 1,279 hierarchical descendants matched the complete 1.3 source with zero additional or missing rows. Count-only returned 1,279. |
| Race Category Excluding Nulls, version 20240606 | All five authored codes matched. Count-only returned five. |
| Exact and unversioned CDCREC lookup | Unversioned resolved to 1.3. Explicit 1.4 returned its supplied code, exposed fragment metadata and rejected a code present only in 1.3. |
| HSLOC lookup | Returned the requested 2022 code and source display |

The matrix preflight passed all 289 checks. A separate synthetic package contained same-version and alternate-version fragments for both native LOINC and SNOMED. Unversioned and installed-version lookups still returned the native codes. Explicit requests for the alternate fragment version returned its supplied marker and rejected native-only codes. The earlier performance results retain their original catalog and measured latencies. [Complete matrix preflight ledger](../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/matrix/catalog-preflight.json) · [Native provider precedence control](../../.agent-scratch/fhirsmith-next/runs/round0-nlm-catalog/native-fragment-control.json)
