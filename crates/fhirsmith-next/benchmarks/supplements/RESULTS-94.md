# Supplement workload vs the JS server (task 94)

The task 87 workload (`gen.py`, 363 requests; the 338 without the 500k supplements are compared)
sent once to three servers on the same edition files and supplements:

- **Rust** before: main `4eee21f`; after: branch `task94-supplement-parity` (binary sha256
  `05ce2b77…`).
- **JS** (the oracle of record): FHIRsmith sqlite-v2 engine `aeeadaa9` (#405), configured by
  `tools/js_oracle.py` from the workload manifest, as `js_compare.py` does.
- **Upstream main**: FHIRsmith `fba0dcd3` with its own providers: SNOMED CT International
  20260701 from its native cache, LOINC 2.82 from `Loinc_2.82.db` (the files the editions were
  converted from), the same ATC, Uzbek pack and installed synthetic supplements as files.
  Used to tell behaviour of the generic JS code (the same on main) from behaviour of the
  sqlite-v2 engine.

Compared as `js_compare.py` compares (status, codes in order, total, `used-supplement`,
`valueset-unclosed`, validation results, looked-up display and `x-review`). The JS answers
are those of task 87 (`task87/runs/js`): 338 of 338 identical.

| | Rust before | Rust after |
|---|---|---|
| agrees with JS `aeeadaa9` | 207 of 338 | **297 of 338** |
| agrees with upstream main `fba0dcd3` | 198 of 338 | 288 of 338 |

(JS `aeeadaa9` and upstream main agree with each other on 285 of 338.)

## What changed, per kind

Each kind was first checked with the workload request against both JS servers.

| kind | JS answer (`aeeadaa9` and main) | JS code | Rust change (commit) |
|---|---|---|---|
| Uzbek LOINC pack applied without being named | applied (controls `uz-*`, `decorate` report it, `uz-lookup` gives the Uzbek display) | `tx/library/codesystem.js` `isGlobalSupplement` hard-codes its url | applied as a global supplement whatever the manifest says (`febf8e6`) |
| SNOMED CT filter on a supplement-only property | lists the supplement's codes active or not (`x-review = draft`, 1k: total 250) | `tx/workers/expand.js` `#supplementFilterConcepts` | the whole-SNOMED-CT active-only rule applies only to an include without filters (`3451ed5`): 179 → 250 |
| `not-in` / `exists false` alone on a supplement property | 422 `FILTER_NOT_UNDERSTOOD` for LOINC and ATC; for SNOMED CT `aeeadaa9` answers, main refuses | `#supplementFilterConcepts` (no enumerable filter) | refused, except for SNOMED CT (`deb85be`) |
| filter on a property the code system has, with a supplement giving it too | the supplement's values are ignored when the code system does the filter; a code system resource does `=`, `in`, `not-in`, `regex` (not `exists`) | `tx/workers/supplement-filters.js` `supplementFilter` / `doesFilter`; `tx/cs/cs-cs.js` `doesFilter` | the filter is the code system's own (`097853f`): ATC `dddUnit = mg` 1,114 → 1,026 (as JS), SNOMED CT `definitionStatusId regex 900.*` 72 → 0 (as JS); ATC `dddUnit exists` is the supplement's (100, as JS). This was the "base difference" of ATC `dddUnit` in RESULTS.md. |
| text filter with a supplement in another language | one search language: the first requested one the code system or a supplement has; for SNOMED CT one the edition has (`grp07` nl: none; ATC `preparations` nl: 9 supplement codes; LOINC `glucose` uz: none) | `tx/cs/cs-api.js` `searchLanguage` (FHIRsmith #335), `cs-snomed.js` `#filterLanguage` | one language for both the system's names and the supplements' (`c3d4a65`); RxNorm keeps searching its English names (main's `cs-rxnorm.js`) |
| `$batch-validate-code` with `useSupplement` at the top level | not applied to the entries (each entry 422 for the unknown property) | `tx/workers/batch-validate.js` `valueSetGlobalNames` | entries start without the top-level supplements (`9e0d717`) |
| `$lookup property=x-review` of a SNOMED CT / LOINC code | no supplement property (ATC: returned) | `extendLookup` of `cs-snomed.js`, `cs-loinc.js` (main) and the sqlite-v2 provider | a lookup of a native-edition code leaves out the supplements' properties (`d061fcc`) |
| `used-supplement` on a page with no supplement concept | reported | `expand.js` `includeCode` (`cs.listSupplements(false)`) | every named supplement of each live code's system is reported (`7a3f371`) |

## Disagreements left (41 of 338)

| kind | requests | example | JS `aeeadaa9` | upstream main | Rust after | why left |
|---|---|---|---|---|---|---|
| SNOMED CT page order of a supplement-only filter | 16 (`filter-ext-{eq,in,exists,regex}` × 4 supplements) | `0023-sct-inst-1000-filter-ext-eq` | 1679003, 3432000, 7784009, … (concept order) | 1365629000, 306222006, 183541002, … (supplement order) | as main | sqlite-v2 order; same codes and total |
| SNOMED CT `not-in` / `exists false` alone on a supplement property | 8 | `0027-sct-inst-1000-filter-ext-notexists` | 200, 100005, 101009, … (inactive concepts too, concept order) | 422 | 200, 254291000, 251893009, … (active concepts, walk order) | sqlite-v2 answers, main refuses; matching JS needs the whole SNOMED CT with inactive concepts in concept order |
| SNOMED CT text plus a supplement filter | 4 (`text-and-filter`) | `0038-sct-inst-1000-text-and-filter` | total 6, unclosed | total 7 (an inactive concept), closed | total 6, closed, main's order | the 6 are JS's; unclosed and order are the sqlite-v2 engine's; main differs from both |
| LOINC `not-in` on a property | 5 (`filter-own-notin`, the control included) | `0144-loinc-none-0-filter-own-notin` (`ORDER_OBS not-in Both`) | 422 `FILTER_NOT_UNDERSTOOD` | 422 | 200 | not a supplement behaviour: JS's LOINC does no `not-in` on a property (`cs-loinc.js` `doesFilter`) |
| ATC (code system resource) `not-in` / `exists` on its own property | 6 (`filter-own-notin` × 5, control `filter-own-exists`) | `0262-atc-none-0-filter-own-notin` | total 1,206 (codes with another value) | the same | 5,970 (codes without the value, also those without the property) | not a supplement behaviour: `cs-cs.js` semantics of `not-in`, and `exists` it does not do (total 0) |
| ATC hierarchy nesting | 2 (`atc-*-5000-text-and-filter`) | `0313-atc-inst-5000-text-and-filter` | 16 top-level rows, `B03A` nested under `B03` | the same | 19 flat rows | not a supplement behaviour: nesting of a filtered hierarchical code system resource |

## Speed of the cells whose answers did not change

`run.py` 3 repeats × (1 first + 4 warm passes), the same machine (12 cores, 62 GiB), one run
each, back to back with the heavy-work lock; load average 4.7-5.8 at the start of the before
run, 2.4-4.6 at the start of the after run. 242 of the 363 answers have the same digest in both
runs; over those, the median of warm(after)/warm(before) is 0.98. Warm medians, ms (smallest
and largest over the repeats):

| request | before | after |
|---|---|---|
| sct-inst-50000-filter-ext-in | 6.8-7.2 | 7.0-7.1 |
| sct-inst-1000-filter-ext-notexists | 6.8-7.7 | 6.8-6.9 |
| sct-req-50000-text-both | 401.5-404.3 | 401.0-403.5 |
| sct-req-50000-filter-ext-exists | 309.7-311.3 | 312.8-321.0 |
| sct-req-500000-decorate | 2,596-2,633 | 2,647-2,660 |
| loinc-req-50000-text-supp-grp | 418.1-421.3 | 422.0-425.1 |
| atc-none-0-filter-own-notin | 20.4-21.1 | 19.9-20.4 |
| loinc-none-0-filter-own-eq | 8.1-8.2 | 11.4-11.7 |
| loinc-none-0-filter-own-regex | 5.1-5.2 | 8.5-8.8 |
| sct-inst-500000-filter-own-eq | 53.0-53.7 | 25.9-26.1 |
| loinc-req-50000-filter-own-regex | 381.1-382.6 | 254.4-257.2 |

Of the 242 unchanged cells, 26 got slower by 1 ms or more and 58 faster. The slower ones:
the four LOINC cells without a named supplement (`loinc-none-0-filter-own-{eq,in,exists,regex}`,
3-6 ms) and, by 1-2.5 ms, `loinc-none-0-batch-validate` and three LOINC text cells with the 1k
supplement: the Uzbek pack now applies to every LOINC request (global, as in JS), so a page
reads its facts from the pack's store as well. The replay manifest already listed the pack as
global, so the replay is unchanged by it. The other 18 are cells with a request-supplied 50k or
500k supplement or the installed 500k one, 1-2 % slower (1.5-6 ms on 175-420 ms; 39 ms on the
2.6 s 500k `decorate`), the size of the run-to-run spread on those cells. Edition-owned filters
with a large supplement got faster (they no longer read the supplement's values).

## Not checked

- Upstream main's SNOMED CT and RxNorm search over a supplement's designations in a language the
  edition has (no such request in the workload).
- The RxNorm rule (two languages, as main's `cs-rxnorm.js`) was read from code, not run; the
  sqlite-v2 engine searches RxNorm in one language like the other systems.
- The 422 for a supplement-only negative filter has no `expression`
  (`ValueSet.compose.include[0].filter` in JS).
