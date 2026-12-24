# Static coverage and pack soundness

**Promotion blocked.** The development and sealed results use the original sequence 16 registry, controlled Java outcomes and hillclimb-v1 manifests. The middle reference is a frozen build of the vendored validator against live TX. All holdout attribution is aggregate only.

## Pack soundness against native Rust + tx.fhir.me

| Split | Exact /80 | Missing / extra | False pass | False fail | U | Tier flips | Median / max MiB |
|---|---:|---:|---:|---:|---:|---:|---:|
| Dev | 63 | 28 / 28 | 2 | 0 | 10 | 0/57 | 77.03 / 114.75 |
| Sealed | 67 | 33 / 14 | 3 | 0 | 8 | 0/48 | 75.09 / 97.31 |

Both splits pass the 78 MiB median gate and have zero refinement violations, including U becoming decisive at a weaker tier. Previous Step 2 flips were 1 and 2. All four AU/IPS pruned witnesses passed. Against native, false fails fell from one to zero on each split. False passes remain above the zero target.

## Engine parity against Java

| Split | Native exact /80 | Missing / extra | Native false pass | Native false fail | Pack exact /80 | Pack false pass / fail |
|---|---:|---:|---:|---:|---:|---:|
| Dev | 67 | 13 / 27 | 0 | 2 | 61 | 0 / 0 |
| Sealed | 65 | 8 / 21 | 0 | 1 | 60 | 2 / 0 |

**Both sealed Java false passes are pack-only by paired verdict**. Native also rejects both. Zero are shared native passes. The third native disagreement is outside that intersection. This isolates the execution path without attributing the cause to a particular component or inspecting sealed cases. Pack exact versus Java changed from live 51/50 and Step 2 61/64 to 61/60. The sealed loss versus Step 2 and the failed sharpness gates matter even though both beat live.

Dev observations guide the next work.

- CARIN EOB is U across tiers. Swiss Condition is V/U/U/U. The remaining two native-only dev rejections involve US Core MedicationRequest with an unresolved server ValueSet and CRD Patient with detailed ethnicity. Java and the pack both pass these. Check native TX resource forwarding before changing membership.
- Strict controls remain 15/17. Both missed controls actually emit the expected errors. mCODE missing status also encounters RxNorm 06052023. C-CDA's extension typo also encounters incomplete OMB membership evidence. Require independent provider evidence before marking either complete.
- Keep the split sealed. Reproduce pack-specific failures on independent dev controls or retire the split before diagnosis. Do not promote on tier consistency alone.

## What changed

- Validation has three channels. A Parameters reply carries positive or negative evidence. `Server::ask_validation` can return `Ok(None)` after recording a coverage witness. The validator maps that to a nonfatal NoService warning and retries undecided batches individually. Real errors still use the error channel. Network servers retain their original behavior.
- A missing compact predicate stays on its clause until membership is tested. A matching alternative can decide the union. An unresolved exclusion still prevents a positive proof. A second coding gets a chance on unsupported requests. Incomplete display checks retain their own coverage notes.
- System recognition uses registry editions, signed declarations, mounted defaults and a generated list of 39 support-package URLs. This list supplies no concepts. A complete provider can disprove a code. A declaration alone cannot. Unknown URLs receive the ordinary terminology decision. Listed membership remains independent of code existence.
- The same signed directory serves canonical existence and lazy resource lookup. Explicit routes retain precedence. A pruned hit records its slot and RID. Only executable CodeSystems qualify for fallback answers. A single-candidate allocation avoids duplicating the URL index.
- The builder now includes canonical example Questionnaires after the main package and skips duplicates. The local unsigned SDC 4.0.0 rebuild found 34 such entries including PHQ-9 at RID 153. Existing signed bytes lack that resource. SDC ServiceRequest still needs a newly published leaf and a fresh end-to-end check.

## Measurement rules

Counted issue tuples retain severity, indexed location, rule and multiplicity. An error or fatal is I. An error-free incomplete pack answer is U. A complete error-free answer is V. False pass means V against I. False fail means I against V. Native and Java have no pack completeness bit. Warnings alone count as V. A disagreement localizes a difference in execution paths, without establishing clinical ground truth.

Use the [frozen replay procedure](HILLCLIMB-EVAL.md). The new `native` command checks batches and fingerprints each reference. Both oracles use local packages, the same loopback cache-id adapter, example URL policy and regional SNOMED choice. Native reference SHA-256 is `4fccfbe1bda2e1ee7f9f1a259a1b228d9e7bbc7d990cf956efc11bbc92395bf2`. Live TX can change. Reuse frozen references between candidates.

Candidate `7e594ad0c1fc6b02f089851ebb4630b71ac2a16677506d1f0edcedc46311bf5e` is 16,290,903 bytes, 4,400,185 with Brotli-9. ABI 2 retains exactly five env imports. Each official split has 80 Full observations. The refinement denominator also includes extra tier probes. The memory gate uses the median WASM linear high-water mark for the 80 Full runs.

## Reproduce the inventory

Use Node 26 from the repo root. Supply a verified registry snapshot, with each ready R4 leaf at `.fhirpack/coverage/<fileSha>` or the corresponding local npm package under `~/.fhir/packages`. The scan checks SHA-256 before opening SQLite. Local npm fallback trusts the installed index and package files. It makes no validation requests.

```bash
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
node scripts/static-coverage-audit.mjs /tmp/bja/snap .fhirpack/static-report
cmp .fhirpack/static-report/support-systems.txt crates/wasm-runner/src/support-systems.txt
```

The snapshot digest is `1637494c9056a8488417294471b4dc507f145d971816452e6392af43fd055009`. The two optional arguments override the flat leaf cache and `/tmp/tx-support-stage/fhir.tx.support-1.0.5/package`. The audit uses the composer's Rust dependency resolver, including R4 aliases, and applies the ambient THO fallback. The generated `coverage.json` contains the complete rankings. `coverage.md` lists the top 20 in each group.

Count each package version once per system and each authored ValueSet resource once per system. Copies across releases count separately. Include direct SD bindings resolvable within the package closure. Imported ValueSets contribute at their definitions. These are availability estimates at URL granularity. They do not guarantee a requested historical version, transitive membership, display language or licensing. A compact predicate qualifies only for the editions listed under `coveredBy`.

## Inventory results

All 1,500 ready R4 versions scanned, 1,460 from verified SQLite and 40 from local packages. Zero unresolved dependency coordinates. The scan counted 250,919 ValueSet resources, 71,141 distinct directly resolved binding targets across package versions and 21 canonical kinds.

| Cumulative mounts | Missing URLs | Package/system pairs | ValueSet/system pairs |
|---|---:|---:|---:|
| Closure, built-ins and registry editions | 1,764 | 7,787 | 48,504 |
| Add fhir.tx.support 1.0.5 | 1,742 | 6,587 | 18,992 |
| Add fhir.dicom 2025.3.20250714 | 1,741 | 6,586 | 18,986 |
| Add ihe.formatcode.fhir 1.6.0 | 1,740 | 6,552 | 18,956 |

Prioritize support first. It closes 1,200 package/system pairs and 29,512 ValueSet/system pairs. ICD-10-CM alone affects 119 package versions and 19,619 sets. ISO subdivisions affect 186 versions and CVX affects 158. Check the IHE URL spelling and namespace before assuming a similarly named provider satisfies a binding.

Of 5,522 distinct filter tuples, 5,499 have no matching projection across the pinned editions. The uncovered counts are 4,015/4,035 SNOMED, 1,344/1,347 LOINC and 140/140 RxNorm. This measures predicate diversity, not validation frequency. SNOMED strict descendants of 105590001 affect 42 package versions and 404684003 affects 41. The missing inclusive root 762766007 affects 41. LOINC SCALE_TYP = Doc affects 21. Extending a bitmap root list only addresses inclusive is-a. Other operators need their own evidence.

## Tests

The matrix drives the actual in-process Parameters boundary through 4 CodeSystem contents × 3 coding inputs × 11 ValueSet shapes × 4 capability tiers. It also checks alternate codings and all 21 observed canonical kinds plus NamingSystem and a synthetic future type. Compact and Sparse share terminology for retained inputs. Separate directory tests distinguish pruned hits from typos. Both optimized matrix tests finished together in 170 ms on this host, excluding compilation. Debug builds take longer.

```bash
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_OPT_LEVEL=1 \
  cargo test --manifest-path crates/wasm-runner/Cargo.toml --release matrix
```

Trust 10, compose 3, builder 5 and runner 17 tests passed, including a signed round trip through the actual candidate WASM. Vendored validator library passed 383 with one pre-existing ignore.

The vendored TX workspace passed 772 library tests (557 in fhirsmith-next, 215 across ECL, fuzz and import), with 48 ignored. Its existing lockfile lacks five compression dependencies. The run used an isolated manifest and lockfile with offline resolution against symlinked vendored sources. Repository lockfiles were left unchanged.
