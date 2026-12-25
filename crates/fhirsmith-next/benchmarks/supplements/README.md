# Supplement workload (task 87)

How CodeSystem supplements take part in expansion, filtering, text search, validation and
lookup, for each way a supplement reaches the server. Results: [RESULTS.md](RESULTS.md)
(task 87), [RESULTS-89.md](RESULTS-89.md) (task 89: on-disk supplements and request-supplied
indexing), [RESULTS-94.md](RESULTS-94.md) (task 94: answers matched to the JS server).

## Files

- `gen.py --out DIR` writes the synthetic supplements (`DIR/supplements/`), the server
  manifest (`DIR/manifest.json`), one request body per request (`DIR/bodies/`) and the
  request list with digests (`DIR/requests.json`). Codes are taken from the edition files at
  an even stride in concept-id order, so the same editions give the same workload.
- `run.py --work DIR --binary BIN --out OUT` starts the server once per repeat, sends every
  request once in list order (*first*: the first time that process sees the request;
  earlier requests may already have read the same edition pages), then the whole list
  `--warm` more times (*warm*). It records status, digest of the normalised body, client time
  and the server's peak resident memory during each request (VmHWM, reset before each
  request through `/proc/PID/clear_refs`). Answer reuse is `off` unless `--reuse` says
  otherwise. The whole run holds the heavy-work lock.
- `table.py RUN [RUN2]` tabulates a run, or compares two: answer digests request by
  request, and times side by side. `results_tables.py BEFORE AFTER` writes the tables of the
  results files.
- `js_compare.py --work DIR --rust RUN --out OUT [--js CHECKOUT]` sends the requests without
  the 500k supplements to a JS FHIRsmith checkout configured by `tools/js_oracle.py` from the
  same manifest and compares the answers with a Rust run kept with `--keep-bodies`.
- `startrss.sh BIN OUT` (`WORKDIR` holds `work/`): resident memory and time to ready after
  start, with and without the installed supplements; `FRESH=N` adds N starts with an empty
  supplement index directory, which build every index.

## Server content

`manifest.json`: SNOMED CT International 20260701 and LOINC 2.82 (the `tx-terminology/1`
files of `editions-t1`), the ATC 2026 CodeSystem of `fhir.tx.support#1.0.4` (6,996
concepts), the real Uzbek LOINC language pack `loinc-supplement-uz` 2.82 (24,650 concepts,
designations only; global in the replay manifest, applied here by `useSupplement` like the
others), and the installed synthetic supplements. `max_request_bytes` is 256 MiB so that
the 106 MB request-supplied supplement is accepted (the default, 32 MiB, refuses it).

## Supplements

Synthetic supplement `urn:task87:supp:<base>:<mode>:<size>`, version 1, one concept per
sampled base code. Concept *i* has

- a designation `nl` "*base display* `grp`*NN* `kv`*NNN*" (NN = i mod 20, NNN = i mod 1000),
- `x-review` (code): `approved` for i mod 20 < 14, `draft` for 14-18, `retired` for 19,
- `x-score` (string): (37 i mod 1000) as three digits,
- every tenth concept, a property the base also owns: SNOMED CT `definitionStatusId =
  900000000000073002`, LOINC `ORDER_OBS = Both`, ATC `dddUnit = mg`.

| base | installed, in memory | installed, on disk (`LayerStore`, 1,024 concepts or more) | with the request (`tx-resource`) |
|---|---|---|---|
| SNOMED CT (534,402 concepts) | 1,000 | 50,000; 500,000 | 1,000; 50,000; 500,000 (3 requests) |
| LOINC (252,207; supplement codes from the 108k non-part codes) | 1,000 | 50,000; the Uzbek pack 24,650 | 1,000; 50,000 |
| ATC (6,996) | 1,000 | 5,000 | 1,000; 5,000 |

Every request names its supplement with `useSupplement`; a request-supplied one also sends
it as `tx-resource`.

## Requests

Per base and supplement (the request name is `NNNN-<base>-<mode>-<size>-<effect>`):

| effect | request |
|---|---|
| `decorate` | `$expand`, count 100, `includeDesignations`, `property=x-review`, `displayLanguage=nl`, of SNOMED CT `is-a 64572001`, all of LOINC, all of ATC |
| `filter-ext-{eq,in,notin,exists,notexists}` | `$expand` count 50 of an include with `x-review` `= draft`, `in draft,retired`, `not-in approved,draft`, `exists true`, `exists false` (a property only the supplement has) |
| `filter-ext-regex` | `x-score regex 1[0-4][0-9]` |
| `filter-own-{eq,in,notin,exists,regex}` | the property the base also owns: `= v`, `in v,zz-none`, `not-in v`, `exists true`, `regex` on the first three characters of v |
| `text-supp-grp`, `text-supp-kv` | whole system, `filter=grp07` (5% of the supplement) / `kv042` (0.1%), `displayLanguage=nl`: matches only through supplement designations |
| `text-both` | `filter=fracture` / `blood` / `preparations`: matches base displays and supplement designations |
| `text-neither` | `filter=qqqzzx` |
| `text-and-filter` | `x-review = draft` and the `text-both` word |
| `validate-in`, `validate-out` | `ValueSet/$validate-code` against `x-review = draft`, a draft code / an approved code |
| `validate-notin` | against `x-review not-in approved`, an approved code |
| `batch-validate` | `ValueSet/$batch-validate-code`, the `x-review = draft` value set, 200 codings (every fifth code of the 1k sampling; 50 are draft or retired) |
| `lookup` | `CodeSystem/$lookup` of a draft code, `property=x-review`, `displayLanguage=nl` |

Mode `none` is the control: the same request with no supplement parameters. For the
`filter-ext-*`, `text-and-filter` and `validate-*` effects the control answers 422 (the
property is unknown without the supplement); the `filter-own-*` control is the base's own
filter. For the Uzbek pack: `uz-decorate` (all LOINC, count 100, `displayLanguage=uz`,
`includeDesignations`), `uz-text-supp-grp` (`filter=plazmada`, which only Uzbek
designations contain), `uz-text-both` (`filter=glucose`), `uz-lookup`, each with and
without the pack. The request-supplied 500k supplement is sent only for `decorate`,
`filter-ext-eq` and `text-supp-grp`.

363 requests in all.
