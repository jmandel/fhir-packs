# Wave 1 · Static terminology and soundness

## What changed

- One validator, one terminology engine, full package sources and optional full editions. Removed the projection, sparse export, completeness and selected-row lock paths, including the obsolete matched-row benchmark writer. The resolver's worklist still computes scoped winners and tombstones. Unrouted definitions remain reachable through the signed directory.
- No vendored terminology reader used `listed_order`. New leaves omit it and share one builder fingerprint. The overlay reuses existing signed guide and edition files except for SDC 4.0.0 and the ambient inputs. A clean bucket rebuild is still required.
- `pack-builder registry --tx-manifest /tmp/tx-ambient-stage/tx-manifest.json --tx-key-env LEAFKEY` takes a separate registry signer via `--key-env REGKEY`. The publisher emits ordinary dependency-free R4 terminology leaves from CodeSystems and ValueSets only. The signed snapshot carries default versions and a locator per canonical. Explicit regional edition selection wins. No runtime TX calls.
- The staged registry contains 1,205 packages, 1,736 versions and 1,500 ready versions. It overlays pinned snapshot `1637494c9056a8488417294471b4dc507f145d971816452e6392af43fd055009` after removing the retired projection fields. Local hybrid signing keys and public test trust were isolated from production. Snapshot SHA-256 is `6ae02580fe88b43ff85a3d660ff4874e7185787497baf257ba96e9b8036d967d`.
- The four signed directories index 1,412 DICOM entries, 2 IHE, 52 TX support and 2 state entries. AU and IPS mounts read zero SQLite bytes for all four before use. Signature and proof metadata still transfer. ISO 3166 AU resolved against 2018 even with 20210120 available. Explicit SNOMED overrides are exercised in the gate.
- Fixed a dropped X-Cache-Id header in the loopback reference adapter. The retired FHIR parameter of the same name is still removed. Session reuse now preserves dependencies already sent to the native server, fixing the spurious missing US Core condition ValueSet during MedicationRequest validation.

## Audit protocol

The scoring unit is a resource. Exact means the counted issue tuples match, including duplicates. An error or fatal issue is invalid. With no errors, incomplete evidence yields unknown. Transitions from unknown to a definitive answer on removing an edition and definitive flips both violate refinement. The gate also scores confirmed mutations separately.

The cold SDK runs use the same loopback replay origin, with staged immutable objects ahead of cached ranges and production. Full selects regional SNOMED, LOINC, RxNorm, NDC, UNII, CPT, ICD-11 MMS, foundation, ICF and OMOP. Partial keeps regional SNOMED and LOINC. Guides keeps the package and ambient sources. Every official resource runs Full. The predefined refinement panel runs both adjacent comparisons. Each run checks ten warm repeats. Baseline comparison uses only the old Full rows.

The first sealed hillclimb-v1 pass with ambient terminology had **2 pack-only false passes**, 0 false fails and 0 flips across 32 comparisons. Retired v1 before inspecting only those failures. Both were missing HL7 URI targets (a Group reference and a NamingSystem identifier). The fetcher had accepted every non-canonical URI. It now applies local validation in known namespaces and keeps unrelated external identifiers opaque. Both retired failures reproduced the expected errors after the fix. These probes do not count as unseen results.

Hillclimb-v2 uses a new deterministic seed, excludes earlier package families, aliases, canonical bases and input digests, and samples five distinct resource types per guide. Verified 80 resources in 16 guides, with zero package ID or SHA-256 overlap against dev and retired v1. Only aggregate v2 outcomes are reported.

## Reference changes and reproducibility

- The CRD dev trace exposed two different problems. An unversioned, package-scoped CodeSystem declaration with no concepts hid a complete local provider. Falling back to that provider exposed an imported race filter whose original publisher's expansion already gave the answer. The shared validator now checks expansion usability, one system, matching version, offsets, flat contents, total and exclusions before using that evidence. It still checks code validity separately. The changes affect both the native reference and WASM. Java stayed fixed.
- US Core MedicationRequest still differs from Java on Medication Adherence warning wording (Rust “SHALL”, Java “should”). The gate counts that difference. Both validators agree on severity and validity.
- Strict dev control limitation: mCODE MedicationRequest detects the missing required status but its unmutated anchor is unknown. VSAC 0.11.0's 2.16.840.1.113762.1.4.1010.4|20170601 has 1,000 of 81,405 entries. Both imported sets have partial expansions and require RxNorm 06052023. The mounted 03022026 edition cannot prove that historical answer. Counting this as a clean detection would weaken the control.
- The first aggregate v2 candidate (engine prefix `828389f6`, before the final dev CRD change) had 69/80 exact vs native, 0 false passes, 1 false fail, 0 flips and 0 refinement violations. Against Java it had 65/80 exact, 4 shared false passes, 0 pack-only false passes and 1 possible false fail. No v2 case material was opened to diagnose these outcomes.
- Final native SHA-256 `db1103976753e3593274699fee7c85e58d98ec95984e1811231fcf6a879a6478`. Final wasm-small SHA-256 `5a70d57a4ad701f72294f729305c4a20d9d28f855d84b18bd70127983a711da7`. ABI 2 has exactly five env imports (now_ms, random_fill, read_at, sleep_us, tz_offset), zero WASI. Raw 16,290,903 → 16,067,220 bytes. Brotli 4,397,875 → 4,320,968 bytes.
- Local staged root `/tmp/wave1-reg`, private audit root `/tmp/wave1-reg/audit`. With AUDIT_DIR set to that root, run `node scripts/eval-gate.mjs native --split dev` with NATIVE_VALIDATOR pointing to the rebuilt native binary. Run the same command with `run` then `compare` using STAGED_REGISTRY pointing at the staged root and CANDIDATE at its wave1.wasm. Repeat for holdout with output restricted to aggregate scores. Use a fresh audit directory when resampling. The temporary keys are local only.

## Verification

| Suite | Passed | Ignored |
|---|---:|---:|
| pack-builder | 4 | 0 |
| pack-trust | 9 | 0 |
| pack-compose | 3 | 0 |
| wasm-runner with M1_WASM | 14 | 0 |
| vendored validator library | 384 | 1 |
| vendored terminology workspace libraries | 772 | 48 |

All 1,186 executed tests passed. The vendored terminology lock was stale, so its offline test run used a separate resolved manifest tree under `/tmp/static-audit/tx` symlinking the repo sources. This leaves the vendor lock unchanged. The runner exercised real editions, all three tiers, four CodeSystem content modes, eleven ValueSet shapes, local URL handling and the canonical-kind matrix. The SDK regression probes, changed JS syntax checks, shell syntax check and `git diff --check` passed.

## Final paired results

| Full, 80 official resources each | Dev | Sealed v2 |
|---|---:|---:|
| Java exact issue multisets, baseline → candidate | 51 → 67 | 46 → 65 |
| Java missing / extra issue tuples | 12 / 16 | 17 / 21 |
| Pack-only / shared false passes vs Java | 0 / 0 | 0 / 4 |
| Possible false fails vs Java | 0 | 1 |
| Native vs Java exact / false passes / false fails | 72 / 0 / 0 | 71 / 4 / 0 |
| Pack vs native exact / missing / extra | 72 / 7 / 6 | 69 / 9 / 15 |
| **Pack vs native false passes / false fails** | **0 / 0** | **0 / 1** |
| Unknown / incomplete incl. invalid | 4 / 4 | 4 / 6 |
| Exact lost / newly incomplete vs baseline | 0 / 1 | 0 / 3 |
| Tier comparisons / violations / flips | 38 / 0 / 0 | 32 / 0 / 0 |
| Median / peak linear memory in MiB | 77.75 / 121.125 | 75.219 / 121.188 |
| Median cold SDK bytes / GETs | 52,392,850 / 529.5 | 50,241,636 / 478.5 |
| Median of warm p95 in ms, concurrent runs | 10.235 | 7.960 |

CARIN EOB, US Core Condition, C-CDA Patient, all five Plan-Net resources, IPA Condition, CRD Patient and SDC ServiceRequest match Java exactly. SDC was already exact. Strict detection improved from 12/17 to 16/17. All 17 confirmed mutations were invalid, 14 with exact issue tuples. The score requires paired evidence on the valid anchor too.

**Hold release.** Both splits pass memory and tier refinement. Dev fails strict detection. V2 fails soundness and Java safety. The four shared false passes require investigation in the native/reference path. The sealed aggregate cannot establish the cause of the single false fail. Preserve v2 until explicitly retired. Do not claim equivalence from the absence of pack-only false passes.

Tracked implementation and tests relative to the checkpoint span 52 files, +592 / −7,726 lines, net −7,134 (Rust alone −6,948). The new report is counted separately. No production release, bucket changes or web edits. The CLI rejected both retired flags in local probes. The production CLI end-to-end suite requires the rebuilt catalog and was not run.
