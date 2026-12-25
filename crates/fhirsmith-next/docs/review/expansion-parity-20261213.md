# Expansion parity investigation, 13 December 2026

## Inline CodeSystem ordering

The original `server-quality-2e26180/fuzz-quality` run against JavaScript
`459edea1` used R4, profile `minimal`, seed `20261213`, scale 1, and
`fhirsmith_expansion_order: false`. Of 395 valid comparisons, 368 matched
strictly and 6 had known nonsemantic variations. All 21 remaining differences
involved shared children with multiple parents in inline CodeSystems.

| Cases | Original classification | Difference |
| --- | --- | --- |
| 13 `eflag` cases | Order only | The shared child appears later in written order than in a hierarchy walk. |
| `eflag-r4-00005` through `00010` | Semantic | Each request sets `sort`. JavaScript places `DAG1` after `A1`. Rust places it last. All 11 codes are present on each side. |
| `expand_inline_cs-r4-00005` and `00008` | Semantic | Page boundaries change which codes a client receives. For `00008`, the second code on a two-code page is `DAG_SHARED` in JavaScript and `D1_1_C1` in Rust. |

For a JavaScript-order comparison, run the same cases with
`tx-fuzz run --upstream-order-editions`. The switch also controls inline
CodeSystems through the generated Rust manifest. Check the environment for
`FHIRSMITH_EXPANSION_ORDER`, which takes precedence over the manifest.
Keep the written-order run separate and preserve the original classifications.
[The paging tests](../../tests/core/expand_walk_order.rs) exercise both modes
with a shared child.

## Installed VSAC expansion fallback

The package `us.nlm.vsac#0.24.0` contains all rows for
`http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.4`.
Its two imports contain 29,842 codes (`2.16.840.1.113762.1.4.1010.5`)
and 49,509 codes (`2.16.840.1.113883.3.88.12.80.17`). Their union matches
the parent's 79,351 distinct codes. Concatenating the imports produces
a different order from the parent's stored expansion. For a page comparison,
use the same import traversal on both servers.

When the requested RxNorm version is unavailable, JavaScript's
`tx/workers/expand.js` selects the stored expansion for each affected import.
Rust selected the same fallback but checked completeness against catalog
metadata stripped of `expansion.contains`. This caused a false
`0 of 29842 codes` refusal.

The fix restores detached rows only after selecting the fallback. The
completeness check, annotation lookup, and hierarchy reconstruction share
the restored expansion. The catalog retains its compact representation.
A changed backing file surfaces a read error. A genuinely partial expansion
still fails the completeness check.

[Expansion tests](../../tests/core/stored_expansion.rs) cover direct hierarchy,
imported rows, active filtering, and partial rejection.
[Storage tests](../../src/indexed/text_index.rs) check file-backed restoration
and changed files. A remaining cost to measure is that `SourceFile::contains`
parses the entire package resource for a fallback. A narrow Serde projection
could skip allocating the compose during that read.

## Controlled comparisons

The [run directory](../../../.agent-scratch/fhirsmith-next/runs/upload-parity-ffc3ae6/)
holds the `fuzz-{base,new}` and `order-{base,new}` reports. Both builds used
the same 395-case seed, nine families, JS commit and comparator. Case IDs,
status pairs, tiers and signatures matched between builds within each mode.
No server errors or offline cases were excluded.

| Rust mode | Byte exact | Canonical exact | Known diagnostics | Order only | Semantic |
| --- | ---: | ---: | ---: | ---: | ---: |
| Written order | 214 | 154 | 6 | 13 | 8 |
| JavaScript order | 214 | 175 | 6 | 0 | 0 |

For the installed VSAC test, `traffic.json` points to the three original
0.24.0 package files. With a page size of 1,000, the baseline returned 422
and the patched server returned 200. The entire normalized JSON digest
matched the saved JS pilot for the same request, including row order and
displays (`fb1cd6df0805aedd93e8ebb35803fde553e49a582a709b1b0297008f6b81f35f`).
The generated expansion timestamp and identifier are omitted. This verifies
the first page. The full union counts above are source checks.
The [24 MB POST](../bench/upload-paths.md) uses a different package version.

A second JavaScript-order run with seed `20261214` had identical case
classifications for both builds, with 218 byte exact, 173 canonical exact
and four known diagnostic variations. Across the two seeds there were 790
comparisons, including repeated cases. No ordering default or comparator
rule changed.

The replay check found zero normalized changes in 3,534 R4 and 206 R5 calls
against the prior Rust server. The saved JS comparisons still have 43 R4
and three R5 differences. Official suite outcomes were unchanged at 2,194
passed, eight failed and 25 skipped for R4, and 2,211 passed, eight failed
and eight skipped for R5.

The release build passed all 568 library and 100 core integration tests,
including the fixture-dependent cases. Rust formatting and Clippy with
warnings denied passed for the server crate.
