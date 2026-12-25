# Loading SNOMED releases from existing caches

The replay profile serves 21 distinct SNOMED version URIs. Nine use existing sqlite-v2 editions. One comes from a historical RF2 Snapshot described below. Eleven were converted from original FHIRsmith binary `.cache` files. The offline importer reads its embedded version, checks for known source defects, builds the clinical and text indexes, and publishes an edition and ordinal sidecar together. The standalone Rust process reads the resulting local files.

## Rebuild the eleven additions

Use the FHIRsmith checkout at commit `d03ebc17dd39a4933923f008042be0a7ce3c3dd4` and its installed dependencies. The native Node modules in this workspace were built for Node 24. Each completed import publishes a source-addressed directory under `state/snomed-cache` with an `edition.json` receipt containing the source digest, embedded version and hashes of the generated files. Startup verifies those output hashes and the expected source digest in the replay manifest. Re-running the import reuses a published release. A failed import cannot publish a partial edition.

```sh
for name in sct_au_20230731 sct_be_20231115 sct_ch_20230607 sct_ch_20260607 sct_dk_20250930 sct_es_20250510 sct_intl_20240201 sct_intl_20240801 sct_ips_20241216 sct_nl_20240930 sct_se_20231130; do
  python3 tools/import_snomed_cache.py "../.agent-scratch/tx-bucket-cache/$name.cache" \
    --fhirsmith ../.agent-scratch/engine-pr-fixes/cut --destination state/snomed-cache
done
```

Read the embedded URI from the receipt when installing another cache. Put the path to that receipt and its `source_sha256` in `editions`. An exact version request resolves by URI. Without a version hint the profile retains its configured first edition. A `default-to-latest-version` request constrained to a national family selects the newest installed release within that family.

## Verified catalog

| Edition family | Installed releases |
| --- | --- |
| International | 20240201, 20240801, 20250201, 20260701 |
| United States | 20230301, 20240301, 20250301, 20250901 |
| Netherlands | 20240930, 20260930 |
| Switzerland | 20230607, 20260607 |
| Belgium, Sweden | BE 20231115, SE 20231130 |
| Australia, Denmark, Spain, United Kingdom | AU 20230731, DK 20250930, ES 20250510, UK 20261021 (task 83; was 20230412) |
| IPS, LOINC extension, unpublished test edition | IPS 20241216, LOINC 20261021, XSCT test 20250909 |

With the replay profile running, `python3 tools/check_snomed_editions.py` verifies all 21 through HTTP. For each, it requests a direct offset, compares the ordered codes with the edition walk, looks up a returned code and validates it with the exact version. It also verifies latest-by-family selection. The separate acceptance suite exercises overlays and mixed-provider pages.

## Limits of the source data

Multiple cache builds can carry the same release URI. The profile exposes one accepted build per URI. Earlier US 20250901 and test cache variants have documented data loss and usable replacements. The sole local Danish 20260331 cache fails the original importer's quality checks: all 529,823 concepts lack module identity, no primitive status survives, and eleven refsets collapse onto a single concept. The older XSCT 20250814 test cache likewise lacks module and primitive-status data. Neither defective release is installed. Denmark 20250930 and IPS 20241216 both passed import and HTTP checks. Older cache formats omit facts they never recorded, including concrete attribute values before v19.

The recorded corpus also names exact versions absent from the available caches, including UK 20240605, US 20240901, SE 20251130 and International 20260201. A different date from the same family cannot reproduce an exact-version request. The public inventory inspected during this build exposed no newer Danish binary or alternative IPS object. This inventory is separate from licensed releases distributed as RF2. [Public cache inventory](https://storage.googleapis.com/storage/v1/b/tx-fhir-org/o?versions=true) · [Pinned cache importer](https://github.com/HealthIntersections/FHIRsmith/blob/d03ebc17dd39a4933923f008042be0a7ce3c3dd4/tx/importers/import-sct-v2-cache.module.js)

### UK Edition 20261021 (task 83)

UK 20261021 replaces UK 20230412, whose cache had no language reference set data (1 `designation_acceptability` row, every display an FSN). The public bucket's `sct_uk_20261021-21.cache` (1,791,871,280 bytes, MD5 `DvzTiow4LZ5iqfW5Ada3oQ==` as the bucket lists it, SHA-256 `d7aba1a9139238b36348e132576c3a0dbc8621c66fd8170e94e8f0ec6975c327`) is cache format 21. It has 5,665,727 language reference set rows.

The importer of PR #405 as of `9c4e9c64` stops on this cache with `property 1142139005 defined as both concept and literal`. Two inactive relationship records of the inactive concept 149501000000101 (an HPV vaccine product, inactive since 2022-09-28) have the concrete attributes 1142139005 and 1142140007 as their type, with concept targets. The same two attributes carry 35,711 and 77 concrete values. A sqlite-v2 property has one value kind. Main's provider never reads inactive relationships (`cs-snomed.js` `getConceptRelationships`). It shows neither attribute on 149501000000101 and returns no concept for `1142139005 = 38112003`. The fix leaves out such inactive rows in both SNOMED CT importers (cache and RF2) and counts them as `inactiveConcreteTypeRelationshipsSkipped` (FHIRsmith branch `cs-provider-module-1121-ukfix`, `29752703`, checkout `engine-pr-fixes/cut-uk`; not yet upstream). No other installed SNOMED CT edition has a concept-valued property whose code is a concrete attribute in any installed edition (`runs/task83/clash-editions.txt`). UK 20230412 has the same two inactive links but no concrete values, so it imported.

```sh
PATH=$HOME/.nvm/versions/node/v24.16.0/bin:$PATH python3 tools/import_snomed_cache.py sct_uk_20261021-21.cache \
  --fhirsmith ../.agent-scratch/engine-pr-fixes/cut-uk --destination ../.agent-scratch/fhirsmith-next/editions/snomed-cache
```

The import took 306 s (peak 5.1 GiB) with no cache quality warnings. It left out the 2 rows. The edition has 1,158,631 concepts (844,480 active), 3,587,678 designations, 5,665,727 acceptability rows and 322,371 concrete values. No active concept is displayed by its FSN (`195967001` Asthma, `138875005` SNOMED CT Concept). The receipt `editions/snomed-cache/d7aba1a9…c327/edition.json` pins `edition.db` (2,757,861,376 bytes, SHA-256 `ee1108a56559639496731548d266927c3fe43c5dec88db83afb1d7995accbee7`) and its `.ordinals` (7,704,576 bytes, SHA-256 `0ed72e3149041bccbaa446c6a83430b901706de3b4e9628c74e47abcd9676833`). It has no `.words` index, like the other cache imports. The JS compatibility check passes with no known difference. On ten `$lookup`, `$validate-code` and `$expand` requests, this server and tx.fhir.org agree on status, result, display, version, name, message, total and the first ten codes and displays. [Run](../../../.agent-scratch/fhirsmith-next/runs/task83)

No recorded request pins UK 20230412. The IG corpus names the UK edition by module only (18,034 times, which selects the newest UK release), by 20240605 (81) and by 20211222 (5), all in the five `fhir.nwgenomics.nhs.uk` builds, which are not in the replay builds. The 20,075 mentions of 20230412 are in recorded tx.fhir.org responses. In the official suite it appears only in the general-mode expected message of `bugs/sct-ver`, which no manifest passes.

## Reconstruct the US March 2025 edition offline

The September 2025 US RF2 Full release contains the March component history. Its package metadata names March as the previous release. The historical module dependency refset pins the two US modules to 20250301 and their International dependencies to 20250101. The reconstruction applies those dates to all five modules in the source, selects each component's latest eligible revision and preserves inactive components. The 161 active US-specific concepts with March effective times agree with NLM's March release announcement. The original March ZIP has published MD5 `f7dacd0a987a0358ae5caea064070e05`. It was unavailable for a byte comparison. [NLM release archive](https://www.nlm.nih.gov/healthit/snomedct/archive.html)

Given the unpacked licensed September US RF2 package, Node 24, Python 3.11 or newer, and the pinned FHIRsmith checkout above, run from the repository root with a new output directory. The local build uses no network.

```sh
python3 tools/reconstruct_us_20250301.py "$licensed_package" "$work/Snapshot" \
  --fhirsmith ../.agent-scratch/engine-pr-fixes/cut --install state/snomed-rf2
```

The tool verifies all 23 upstream input hashes and all 23 derived file hashes and row counts. It publishes a native database and ordinals with a receipt keyed by the hash of the file inventory. Within RF2, these families cover concepts, descriptions, text definitions, inferred and stated relationships, concrete values, OWL, identifiers, language, other content, map and metadata refsets. The importer reads inferred hierarchy and concept-valued refset members. The source Snapshot also retains stated relationships, OWL and non-concept refset members outside that native representation. [Pinned file inventory](../../tools/us_20250301_rf2_hashes.json)

An independent row-by-row check reproduced every delivered September Snapshot family from the Full history and verified each historical output against the latest eligible source revision. The March result contains 12,673,794 rows, including 527,311 concepts (378,285 active). The native build stored 149,412 normal forms with zero failures. An exact-version HTTP check verified lookup, validation and the three ordered codes beginning at offset 189,142.

Twelve original cancer-reporting validations were also run against the pinned FHIRsmith worker. The six cohort codes and all six captured display strings are active in March. Three strings are US preferred terms, two are alternate synonyms and one is a fully specified name. All twelve validation booleans agreed. Seven pinned responses used a different active display from the capture, one selected the 20230301 version through its ValueSet constraint, and four differed only in diagnostic traces. All twelve contained differing traces. These controls distinguish installed data from response projection and historical deployment behavior.

The same twelve requests then ran through the Rust HTTP endpoint with March as the newest US release. A local inline overlay supplied the setup resources associated with each recorded session. All twelve returned HTTP 200 and matched the pinned worker under the strict contract comparator, including the source ValueSet's explicit 20230301 restriction on call #32.
