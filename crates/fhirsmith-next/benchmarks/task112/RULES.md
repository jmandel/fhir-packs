# Task 112: rules fixed before any timing

Written and committed before the first timed request. Task 56's rules (`benchmarks/task56/RULES.md`) apply except
where this file says otherwise. Nothing here is changed after results are seen; if something has to change, every
server of the affected table is re-run and `benchmarks/task112.md` says so.

## Servers

| name | what |
|---|---|
| rust-now | `fhirsmith-next` `main` 037294c release build (`task112/server-main`), `--answer-reuse off`, `FHIRSMITH_EXPANSION_ORDER=off`. The Rust reference column. |
| rust-96 | the coordinator gate binary of task 96 (`task96/server-coord`), the last `main` before the parity tasks 97-111, same options. Shows what the parity work changed. |
| rust-fix | the binary of this task's branch with its fixes, same options (timed after the fixes; the before/after tables compare it with rust-now). |
| js-main | FHIRsmith upstream `main` fdb43e97 (`task100/js-main`), built-in providers. The oracle. |
| js-405 | FHIRsmith PR #405 branch 8357c618 (`task100/js405`, sqlite-v2 engine on the tx-terminology/1 files). |

JS configuration as task 56 (`runs/task56/scripts/common.sh`: `cacheTimeout` 30, `expansionCacheSize` 1000,
`expansionCacheMemoryThreshold` 0, one Node 24.16.0 process), plus the loopback-only preloads every later task used,
`--max-old-space-size=8192` and `closure` off. Started by `task112/scripts/start-js.sh`.

One server at a time, pinned to CPUs 0-2,6-8; the driver on 3-5,9-11. Every step that runs a server holds
`~/hobby/.agent-scratch/fhirsmith-next/heavy.lock`. The load average and the five busiest processes are recorded
before each start (`matrix.py`).

## Catalogs

- **A, task 56's shared catalog on tx-terminology/1 files**: SNOMED CT International 20260701, LOINC 2.82, RxNorm
  03022026, packages hl7.fhir.r4.core 4.0.1, hl7.terminology 7.0.1, hl7.fhir.us.core 6.1.0, hl7.fhir.uv.ips 1.1.0 and
  2.0.0, us.cdc.phinvads 0.12.0, us.nlm.vsac 0.24.0 (`benchmarks/format1/setup.sh`; Rust manifest
  `catA/manifest-shared-t1.json` with `"hgvs_validation_url": null` for rust-now and rust-fix). js-main reads the same
  releases from its own files (SNOMED CT cache `sct_intl_20260701-21.cache`, `Loinc_2.82.db`, `rxnorm_03022026.db`);
  js-405 reads the same tx-terminology/1 files as Rust.
- **A+VSAC**: catalog A plus the seeded VSAC snapshot `task110/live/seed024/latest` (7,877 value set versions, made
  from us.nlm.vsac 0.24.0). Rust only (start-up, memory, VR01, EX04, FS01); the JS VSAC provider needs a synced
  database and is not set up here.
- **C, OMOP and UNII**: the two task 109 editions (`task109/editions/omop-20240716.db`, the 189-concept CI subset, and
  `unii-2024-06-22.db`, 154,561 concepts) plus hl7.terminology 7.5.0; JS reads `omop_v20250227.db` and
  `unii_20240622.db` with its own providers, as task 109's `js_light.py`.

## Cases and request lists

- Task 56's 20 cases on both pools, task 56's lists unchanged (`benchmarks/task56/lists.json.gz`), on catalog A.
- New cases (`benchmarks/task112/cases.py`, seed `task112-2026-11-25`, list sizes as task 56: n = min(100,
  floor(unique / 2))), pool `new` on catalog A unless named:

| case | request |
|---|---|
| TR01 | `ConceptMap/$translate?system&code&targetsystem`, no map url: every (source, code, target) of the packages' maps |
| BV01 | `CodeSystem/$batch-validate-code`, 10 entries (system + code), SNOMED CT and LOINC codes of task 56's LK01/LK02 lists |
| BV02 | the same with 50 entries |
| SR01 | `ValueSet?name=<word>&_count=20&_elements=url,version,name`, words of the packages' value set names |
| SR02 | `ValueSet?_sort=name&_count=50&_offset=<k*50>&_elements=url,version,name`: every value set sorted by name |
| SR03 | `ValueSet?text=<word>&_count=20&_elements=url,version` |
| MD01 | `metadata` (one distinct request: L and L2 are 20 copies) |
| MD02 | `metadata?mode=terminology` (the same) |
| LP01 | LOINC `$lookup` with ten `property` parameters (COMPONENT ... CLASSTYPE) |
| LP02 | SNOMED CT `$lookup` with `property` parent, child, inactive, moduleId, normalForm, normalFormTerse |
| EE01 | `$expand` of task 56's EX01 implicit is-a value sets with `includeDesignations=true&count=20` |
| EE02 | the same with `displayLanguage=en-GB&count=50` |
| EE03 | the same with `count=0` (total only) |
| VR01 | `ValueSet?url=<VSAC url>` (whole resources, expansion rows included) of the VSAC package's value sets that have a compose and expansion rows |
| OM01, OM02 | catalog C, pool `light`: OMOP `$lookup` and `CodeSystem/$validate-code` with the concept's display |
| UN01, UN02 | catalog C: the same for UNII |

## Oracle and answer check

The oracle is an untimed sequential run of all lists against a freshly started js-main (`run112.py oracle`).
Task 56's summaries are used unchanged for its cases (`benchmarks/task56/lib56.py`); the new cases add
(`benchmarks/task112/lib112.py`):

| case | also compared |
|---|---|
| BV01, BV02 | per entry, in order: `result` and `display` |
| SR01-SR03 | the (url, version) of the page in order |
| VR01 | per entry, the (system, code, display) rows of `expansion.contains` (digest) |
| MD01 | per resource type: interactions and operations; system operations. Not compared: server identity fields (name, software, implementation, url, version, date), which differ by design (task 111) |
| MD02 | per code system: uri and the set of versions |
| LP01, LP02 | the set of (property code, value) |
| EE01 | per row: the set of (language, value) of its designations |

Before timing, the oracle's lists are also answered untimed by every other server (`run112.py answers`); the
differences found there are listed in the report with their cause before any time is quoted. During timing every
response is compared with the oracle as in task 56; the table marks a cell "differs N".

Answers of the task 56 cases that changed since task 56 are found by comparing this oracle with task 56's
(`runs/task56/final.json`, FHIRsmith built-in d07b3133) and Rust's answers now with Rust's answers then.

## Timing

As task 56: three repeats, a fresh start per server per repeat, the order rotating; per list pass A (first use,
`L`, 1 client), pass B (repeat, `L`), pass C (first use, `L2`, 8 clients); 20 s cap per pass, 20 s per request;
the common set over all repeats and servers; median per repeat, lowest-highest of the three. Overlapping ranges are
a tie. A case below 10 requests in its common set is "too few requests".

## Start-up and memory

Per start: seconds from process start to the first 200 on `/metadata`; `VmRSS` and `RssAnon` right after that;
`VmRSS` and `VmHWM` after the driver finished. Catalog A with and without the VSAC snapshot, Rust (rust-now, rust-fix)
three starts each.

## Plain statements

The report states, for named requests, the time on each server (as "a LOINC lookup takes 0.45 ms on Rust and 0.70
ms on js-main"), how long a cheap request waits behind expensive ones where that was measured, and for each fix a
micro-experiment that isolates its cause. What was measured is separated from what is inferred.
