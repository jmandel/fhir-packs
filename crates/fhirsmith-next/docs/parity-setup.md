# Upstream Parity Setup & Pure-Rust Tooling

This branch ships everything needed to sync, convert, run, and differentially verify `fhirsmith-next` against upstream `HealthIntersections/FHIRsmith` using **pure Rust** workspace crates (zero Python, zero Node required for edition conversion or setup).

## Workspace Crates

- **`fhirsmith-next`** (`.`): the R4/R5 terminology server.
- **`crates/ecl-compile`**: SNOMED CT ECL parser & compiler.
- **`crates/tx-import`** (`tx-import`):
  - Pure-Rust `tx-terminology/1` writer, CRoaring portable bitmap encoder, and native index builder (`ix_set`, `ix_in`, `ix_by_subject`, `ix_order`, `ix_word`, FTS5 `ix_text_display`/`ix_text_item`, `ANALYZE` stat1-only, `VACUUM`, `PRAGMA integrity_check`).
  - Native Rust importers for all FHIRsmith binary terminologies (`snomed` `.cache` v16–v21 with trailing `descModuleId`/`descEffectiveTime`, `loinc` classic `.db`, `rxnorm` `.db` with `AUI:` atom relationships, `ndc`, `icd11` MMS/ICF/Foundation, `omop`, `unii`; CPT is served natively), plus `tx-import compare-editions` for row-level equivalence verification.
  - `tx-import sync`: crawls a deployed FHIRsmith Atom syndication feed (`/syndication` + RFC 5005 `prev-archive` paging) or reads a local FHIRsmith `config.json` / `library.yml`, consults sibling `/metadata?mode=terminology` to keep only active versions and populate `default_code_system_versions` (pass `--all-archived` to include superseded entries), supports pre-converted `TX_TERMINOLOGY_DB` (`*-v2`) passthrough, verifies SHA-256 digests, caches downloads, converts binary terminologies idempotently via receipts, extracts FHIR packages, and emits a ready-to-run `manifest.json` (with optional `--public-base-url` for reverse-proxy mounts).
- **`crates/tx-fuzz`** (`tx-fuzz`):
  - Pure-Rust R4/R5 differential fuzzer & comparison analyzer (33 stateless families + stateful `$cache-control`/`$closure` + barrier-synchronized concurrency, strict typed JSON comparator with duplicate-key detection and 52 unit tests, Anti-Mirage Coverage Sanity `--strict-coverage`, feature matrix, and Markdown/JSON run diffing).

## Quick Setup From a Deployed or Local FHIRsmith

### Option 1: One-command wrapper script

```bash
# From a deployed FHIRsmith Atom syndication feed:
./scripts/setup-from-fhirsmith.sh \
  --feed https://tx.fhir.org/r4/syndication \
  --r5-feed https://tx.fhir.org/r5/syndication \
  --out ./tx-data --upstream-order

# From a local configured FHIRsmith config.json (reusing its cache dir):
./scripts/setup-from-fhirsmith.sh \
  --config /path/to/fhirsmith/config.json \
  --out ./tx-data --upstream-order

# From a FHIRsmith library.yml + pre-downloaded cache directory:
./scripts/setup-from-fhirsmith.sh \
  --library /path/to/tx.fhir.org.yml \
  --cache-dir /path/to/terminology-cache \
  --out ./tx-data --upstream-order
```

The wrapper builds `tx-import` and `fhirsmith-next` in release mode, runs `tx-import sync`, pre-builds the package store (`fhirsmith-next --manifest ./tx-data/manifest.json --build-package-store`), and prints the command to start the server.

### Zero-Downtime Live Resync (`SIGHUP` + `scripts/tx-resync.sh`)

`fhirsmith-next` handles `SIGHUP` by reloading its manifest on a background worker while continuing to serve traffic from the previous immutable `Arc<Catalog>`, pre-warming `TerminologyCapabilities`, and swapping atomically (falling back to the active catalogs if loading fails):

```bash
# Resync Atom syndication (and VSAC too if VSAC_API_KEY is set or in ~/tx/resync.env):
./scripts/tx-resync.sh --atom --base-dir ~/tx

# Resync both Atom and NLM VSAC:
./scripts/tx-resync.sh --atom --vsac --base-dir ~/tx --env-file ~/tx/resync.env
```

In systemd deployments, add `ExecReload=/bin/kill -HUP $MAINPID` to `fhirsmith-next.service` and drive periodic resyncs with a `systemd` timer (`fhirsmith-resync.timer` → `fhirsmith-resync.service`).

### Option 2: Direct `tx-import` CLI

```bash
# Dry-run discovery from a live syndication feed:
cargo run --release --bin tx-import -- sync \
  --feed https://tx.fhir.org/r4/syndication --out ./tx-data --dry-run

# Convert a single FHIRsmith binary cache/DB directly (no Python, no Node; atomic write, requires -y/--yes to replace an existing .db):
cargo run --release --bin tx-import -- convert snomed sct_intl.cache ./editions/ --upstream-order
cargo run --release --bin tx-import -- convert rxnorm rxnorm.db ./editions/
cargo run --release --bin tx-import -- convert loinc Loinc_2.83f.db ./editions/ -v 2.83
cargo run --release --bin tx-import -- convert ndc ndc.db ./editions/ --upstream-order -y
cargo run --release --bin tx-import -- convert icd11 icd11.db ./editions/ --upstream-order
cargo run --release --bin tx-import -- convert omop omop.db ./editions/ --upstream-order
cargo run --release --bin tx-import -- convert unii unii.db ./editions/

# Rebuild ix_* indexes on an existing tx-terminology/1 file:
cargo run --release --bin tx-import -- reindex ./editions/sct-intl.db

# Row-level equivalence check between two tx-terminology/1 editions:
cargo run --release --bin tx-import -- compare-editions ./old/omop.db ./new/omop.db
```

## Running the Pure-Rust Differential Fuzzer (`tx-fuzz`)

```bash
# Run full R4+R5 differential suite (stateless + stateful + concurrency):
cargo run --release --bin tx-fuzz -- run \
  --scale 2 --releases r4,r5 \
  --upstream-order-editions --allow-extra-properties --strict-coverage \
  --out /tmp/tx-fuzz-run

# Compare two saved runs:
cargo run --release --bin tx-fuzz -- diff /tmp/run-before/summary.json /tmp/run-after/summary.json

# Run all workspace unit tests (including 52 tx-fuzz comparator/runner tests & 17 tx-import tests):
cargo test --locked --workspace --lib
```
