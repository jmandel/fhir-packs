# FHIRsmith Next

A standalone FHIR R3 (STU3), R4, and R5 terminology server in Rust. It serves ValueSet expansion and validation, CodeSystem lookup, validation and subsumption, ConceptMap translation, `$closure`, `$compare`, and batch validation over FHIR JSON and XML. Axum handles HTTP; SQLite holds terminology editions and client session state. Its answers are compared with the JS FHIRsmith server on the same edition files and with the official HL7 terminology test suite.

## Repository layout

- `src/`: the server (crate `fhirsmith-next`, binary `fhirsmith-next`).
- `crates/ecl-compile`: SNOMED CT ECL 2.2 to FHIR ValueSet compiler, a pure function with no I/O. The server uses it as a library; the `ecl-compile` binary prints the compiled ValueSet ([docs/ecl.md](docs/ecl.md)).
- `crates/tx-import`: converts FHIRsmith terminology databases and caches (SNOMED CT, LOINC, RxNorm, NDC, ICD-11, OMOP, UNII, CPT) to `tx-terminology/1` edition files, rebuilds their indexes, compares two editions, and syncs a data directory and manifest from a FHIRsmith syndication feed or configuration ([docs/parity-setup.md](docs/parity-setup.md)).
- `crates/tx-fuzz`: differential, metamorphic, and concurrency stress fuzzer that sends generated R3/R4/R5 JSON and XML requests to this server and upstream FHIRsmith and compares the answers ([docs/parity-setup.md](docs/parity-setup.md)).
- `config/`: server manifests (`minimal.json` needs no external data; the others name local edition files).
- `scripts/`: setup from a FHIRsmith deployment and live resync.
- `tools/`: Python and shell tools for importing data, replay, the official suite, status runs and benchmarks.
- `tests/`: integration tests and their data. Tests that need local edition files are `#[ignore]` and run with `-- --include-ignored`.
- `benchmarks/`: recorded measurement results and workloads.
- `examples/`: example requests and small Rust examples.
- `data/`: tables compiled into the server.
- `docs/`: reference docs ([index](docs/README.md)); `docs/history/` holds finished reports.

## Build and run

Needs the Rust 2024 toolchain and a system SQLite with JSON and FTS5 (details in [DEPLOYMENT.md](DEPLOYMENT.md)). The workspace `default-members` include the three tool crates, so `cargo build` builds them too; name the server with `--bin fhirsmith-next` when using `cargo run`.

```sh
cargo build --release --locked
target/release/fhirsmith-next --manifest config/minimal.json
```

The server listens on `127.0.0.1:19730` with FHIR bases `/r3`, `/r4`, and `/r5` (and `/tx/r3`, `/tx/r4`, `/tx/r5`).

- What each doc covers: [docs/README.md](docs/README.md).
- How changes are checked, and the current baseline: [docs/evaluating.md](docs/evaluating.md).
- What the server lacks relative to tx.fhir.org: [docs/not-implemented.md](docs/not-implemented.md).
- Measured results and per-task gate log: [STATUS.md](STATUS.md). Task list and decisions: [AGENDA.md](AGENDA.md).

Edition files are in the format `tx-terminology/1`, shared with the JS engine of FHIRsmith's `sqlite-v2` branch ([FORMAT-COMPAT.md](FORMAT-COMPAT.md)); the server refuses any other edition file. FHIRsmith's source databases (CPT, NDC, OMOP, UNII, ...) are converted with `tx-import convert <kind> <source> <dest>`.

QA output, scratch binaries and local databases live outside the repository ([AGENTS.md](AGENTS.md)).

## Examples

With Rust and a system SQLite build supporting JSON and FTS5, start the self-contained profile:

```sh
cargo run --release --locked --bin fhirsmith-next -- --manifest config/minimal.json
```

From another shell, upload a complete terminology for a single operation:

```sh
curl -fsS 'http://127.0.0.1:19730/r4/ValueSet/$expand' \
  -H 'Content-Type: application/fhir+json' --data-binary @examples/inline-expand.json
```

This returns codes `a` and `b`. The same request works at `/r3/ValueSet/$expand` and `/r5/ValueSet/$expand`, and with FHIR XML (`Accept: application/fhir+xml` / `Content-Type: application/fhir+xml` or `_format=xml`). Each base uses its own package and client-cache bindings. All three use the same composition, supplement, paging and batch engine. [R4/R5 operation differences](docs/r4-r5-operations.md)

The local clinical profiles load release-specific core and THO bindings, IANA registries, a LOINC translation supplement and separately installed editions. The mixed request below returned `100150-2`, `mg`, `kg` and `en-US` at offset 1, across an exclusion and a duplicate, on the round-one profile. Its manifest, `config/round-one.local.json`, names edition files of the earlier sqlite-v2 schema, which the server now refuses. The current manifest with local editions is `config/replay.t1.local.json`; the request has not been re-checked on it. [Setup, data paths and API parameters](DEPLOYMENT.md)

```sh
curl -fsS 'http://127.0.0.1:19730/r4/ValueSet/$expand' \
  -H 'Content-Type: application/fhir+json' --data-binary @examples/mixed-expand.json
```

Translate a local priority code using an inline R4 ConceptMap. This works with the minimal profile and returns `normal` in `urn:example:reporting-priority` with equivalence `equivalent`.

```sh
curl -fsS 'http://127.0.0.1:19730/r4/ConceptMap/$translate' \
  -H 'Content-Type: application/fhir+json' --data-binary @examples/translate.json
```

## VSAC value sets

FHIRsmith's VSAC provider (`tx/vs/vs-vsac.js`) syncs NLM VSAC into a local SQLite mirror while
it runs. This server loads a dated snapshot at start instead; `tools/vsac_snapshot.py` makes
the snapshots and refreshes them as the JS sync does: list the catalog
(`ValueSet?_count=1000&_elements=id,url,version,status`), read every version of each URL whose
listed version is new (`ValueSet?url=`), and of each URL VSAC changed since the previous
snapshot (`res/ValueSet/?_lastUpdated=ge<watermark>`). Nothing is removed: a version VSAC no
longer lists stays, as JS keeps its rows.

```sh
# The API key is VSAC_API_KEY in the environment or the .env file; it is sent only to --base-url.
python3 tools/vsac_snapshot.py --root /srv/vsac --env-file .env    # the first run reads everything
python3 tools/vsac_snapshot.py --root /srv/vsac --env-file .env    # later runs read what changed
# Or make the first snapshot offline from a FHIRsmith mirror (or a us.nlm.vsac package directory),
# then refresh: --seed ~/fhirsmith-data/terminology-cache/vsac/vsac-valuesets.db
```

Each run publishes `snapshots/vsac-<UTC time>-<digest>/` (`package/`, one file per version, and
`snapshot.json` with the counts, the package digest and the watermark) and then points `latest`
at it. A snapshot is built hidden and renamed into place once complete and checked, so a
visible one is never half written; a run with nothing new, or whose package is the one `latest`
already holds (every URL it read failed, say), publishes nothing and leaves `latest` as it is. HTTP errors are
retried with backoff; a URL that still fails is tried again after the others; if it fails
again nothing is published and the next run resumes from `work/`, re-reading only what was not
read (`--allow-failures` publishes anyway, keeping those URLs' previous versions and the old
watermark). Exit status: 0 published or unchanged, 2 URLs failed, 1 any other error.

In the manifest, list the snapshot among `resources` (and `r5_resources`):
`{"vsac_snapshot": "/srv/vsac/latest"}`. The link is followed once at start, and the package is
checked against `snapshot.json` (count and SHA-256); a missing or damaged snapshot stops the
server from starting. A refresh is picked up at the next restart. The value sets are served as
JS serves its VSAC provider's: ids `1-<oid>-<version>` (the first value set id space wherever the
entry is listed, and no code system number), every version found by url and version, the url
alone giving the latest; for a canonical the snapshot has, it is chosen over the other files and
packages (not the FHIR core package); compose version pins removed; not listed by a search with
no criterion.

Cost, measured 2026-11-25: the catalog lists 18,841 value sets. A listing page takes 20-30 s and
each URL's history about 1.5 s, so the first snapshot is about 19,000 requests and 8-9 hours (as
the first JS sync is); a refresh is the 19 listing pages, the `_lastUpdated` pages and one
request per changed URL. Start-up with a snapshot of 7,877 versions (431 MB, made with `--seed`
from `us.nlm.vsac#0.24.0`, which also carries expansions): 6.2 s and 830 MiB more than without.
`--canonical URL` or `--limit N` make a small snapshot for a check.

## Implemented scope

| Surface | Behavior |
| --- | --- |
| ValueSet expansion | Includes, exclusions, nested imports, explicit concepts, native filters, selected stored expansions, text and language selection, repeated property projection, count-only and direct offsets. |
| Lookup and validation | Typed CodeSystem lookup, single code/Coding/CodeableConcept validation, and ordered CodeSystem and ValueSet batch validation with shared resource resolution and bulk prefetch. |
| Translation | R4 and R5 ConceptMap type and instance operations, forward and reverse mappings, versioned package maps, request and session maps, and four native SNOMED association maps. Both releases read FHIRsmith's parameter names and report its match shape; value sets may stand for codes in a map. The official `translate`, `translate2` and `translate-check` suites pass where the runner runs them (it skips 22 of their cases on R4 and 6 on R5), including LOINC's implicit maps and SNOMED CT edition-to-edition translation. `$validate-code` on a CodeableConcept reports what the maps say about its codings together. [Release behavior](docs/r4-r5-operations.md#translation) |
| Terminologies | Generic FHIR CodeSystems, LOINC terms/parts/answers, RxNorm atoms and relations, SNOMED CT with ECL 2.2 ([docs/ecl.md](docs/ecl.md)), ICD-11 MMS, ICF and Foundation editions converted from the WHO database, with post-coordination (all 134 official `icd-11` cases pass), NDC products and packages with 11-digit forms, OMOP (domain filter, implicit domain value sets and vocabulary maps) and UNII converted from FHIRsmith's databases, CPT converted from FHIRsmith's database, with its modifier grammar, and procedural UCUM, BCP 47, media types, RFC 3986 and qualified ICF codes. Bundled tables cover ISO countries and currencies, UN M49 and USPS codes. HGVS validation asks FHIRsmith's reference service unless the manifest names another. |
| Supplements | Global, explicitly selected and ValueSet-required layers; language and typed property indexes; bulk page projection. Private resources can arrive inline or through durable client cache sessions. |
| Operations | R3, R4, and R5 FHIR JSON and XML over HTTP, configurable limits, deadlines, bounded blocking work, SIGHUP hot-reload, and admission reserved for point queries. |
| Request traces | With the manifest's `"trace": "request"`, `_trace=true` or `_trace=cold` returns how the server computed the answer (its statements, stored sets, set steps and rows, with times), in the FHIRsmith sqlite-v2 trace format; `cold` bypasses every answer-reuse layer. [docs/trace.md](docs/trace.md) |

## Verify it

The full check of a change (the gate) and its baseline are described in [docs/evaluating.md](docs/evaluating.md). The commands below are its test stage and a quick HTTP check.

```sh
cargo test --locked --all-targets
# Include the edition fixtures, official test package and recorded oracle fixtures installed locally.
FHIRSMITH_EDITIONS=../.agent-scratch/fhirsmith-next/editions-r4dev-t269 \
FHIRSMITH_EDITION_DIR=../.agent-scratch/fhirsmith-next/editions-r4dev-t269/fixtures \
  cargo test --release --locked --all-targets -- --include-ignored
# Against the running clinical profile.
python3 tools/acceptance.py
```

### Compare with the JS server

The Publisher replay has no `$lookup` or `$translate` and touches few editions, so
`tools/coverage_probe.py` keeps a standing comparison with the JS FHIRsmith server: about 900
requests sampled from every edition of a manifest (`$lookup` four ways, CodeSystem `$validate-code`
with a wrong display, also in three display languages, `$subsumes`, implicit `?fhir_vs` expand and
validate of a member and of an unknown code, `$translate`).

```sh
# The Rust server running on MANIFEST (edition paths absolute), and a JS FHIRsmith checkout
# with node_modules (for engine-specific answers, the sqlite-v2 branch that reads tx-terminology/1).
python3 tools/coverage_probe.py --manifest MANIFEST --rust http://127.0.0.1:PORT/r4 \
  --start-js JS_CHECKOUT --out OUT_DIR/coverage.json
```

`--start-js` configures the JS server from the same manifest with `tools/js_oracle.py` (its state
goes next to the output, in `coverage-js/`) and stops it at the end; js_oracle finds its Node
preload files in `../fhirsmith-harness` next to this checkout. `--js URL` uses a JS server that is
already running instead. Each request prints `SAME`, `DIFF-BODY` or `DIFF-STATUS` with both
statuses; the end lists the differing groups (edition, request kind, body or status) with counts
and the totals. The JSON output holds both answers of every request, for a look at one difference.
It names sampled codes, CPT included, so keep it outside the repository.

Earlier performance and replay write-ups are in [docs/history/](docs/history/).
