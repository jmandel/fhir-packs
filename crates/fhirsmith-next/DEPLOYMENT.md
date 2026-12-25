# Deploying `fhirsmith-next` (FHIR R3, R4, and R5)

`fhirsmith-next` is a standalone Rust FHIR terminology server serving **R3 (`3.0.2`)**, **R4 (`4.0.1`)**, and **R5 (`5.0.0`)** from a single binary, paired with the `tx-import` CLI for building and syncing `tx-terminology/1` edition files.

## Prerequisites and building from source

Use stable Rust with edition 2024 support and a C build toolchain. The workspace builds bundled SQLite with JSON and FTS5.

Run `cargo` from the repository root so `.cargo/config.toml` compiles in the tuned jemalloc settings (`background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:-1,oversize_threshold:0`):

```sh
cargo build --release --locked -p fhirsmith-next --bin fhirsmith-next -p tx-import --bin tx-import
target/release/fhirsmith-next --manifest crates/fhirsmith-next/config/minimal.json
```

The default listen address is `127.0.0.1:19730`. The FHIR bases are `/r3` (`3.0.2`), `/r4` (`4.0.1`), `/r5` (`5.0.0`), and `/r6` (`6.0.0-ballot3`), with IG Publisher aliases `/tx/r3`, `/tx/r4`, `/tx/r5`, and `/tx/r6` sharing each release's resource session store. Cache IDs survive restart and are scoped to the release that issued them.

```sh
curl -fsS 'http://127.0.0.1:19730/healthz'
curl -fsS 'http://127.0.0.1:19730/readyz'
curl -fsS 'http://127.0.0.1:19730/metrics'
curl -fsS 'http://127.0.0.1:19730/r3/metadata'
curl -fsS 'http://127.0.0.1:19730/r4/metadata?mode=terminology'
curl -fsS 'http://127.0.0.1:19730/r5/$versions'
curl -fsS 'http://127.0.0.1:19730/r4/$cache-control?mode=start'
```

## CLI flags and environment variables

### `fhirsmith-next` CLI

```sh
fhirsmith-next --manifest PATH [--answer-reuse SPEC]
fhirsmith-next --manifest PATH --build-package-store
fhirsmith-next --help
```

| Flag | Behavior |
| --- | --- |
| `--manifest PATH` | Path to the JSON manifest file (required). Relative paths in the manifest resolve against the manifest's directory. |
| `--answer-reuse SPEC` | Overrides `FHIRSMITH_ANSWER_REUSE` and the manifest's `answer_reuse` object. `SPEC` is `on`, `off`, or a comma-separated list of `layer=on\|off` over `listed_ordinals`, `filter_sets`, and `upload_index`. |
| `--build-package-store` | Loads the manifest, builds any missing SQLite files in `package_store_dir`, prints build counts, and exits without binding a socket. |
| `-h`, `--help` | Prints usage and exits `0`. |

### Environment variables

| Variable | Values | Precedence / Behavior |
| --- | --- | --- |
| `FHIRSMITH_ANSWER_REUSE` | `on`, `off`, or `layer=on\|off,...` | Overrides manifest `answer_reuse`; overridden by `--answer-reuse`. |
| `FHIRSMITH_TRACE` | `off` or `request` | Overrides manifest `trace`. |
| `FHIRSMITH_EXPANSION_ORDER` | `on` or `off` | Overrides manifest `fhirsmith_expansion_order` and `parity` preset. |
| `FHIRSMITH_PACKAGE_STORE_DIR` | Directory path or `off` | Overrides manifest `package_store_dir` (`off` disables the on-disk package store). |
| `FHIRSMITH_PACKAGE_STORE_MIN` | Positive integer | Overrides manifest `package_store_min_concepts` (minimum concept count for storing a package CodeSystem on disk). |
| `ECOSYSTEM_REGISTRY_URL` | Registry base URL, or `off`/empty | Enables/overrides `ecosystem.registry_url` at startup; `off` or empty disables ecosystem delegation regardless of the manifest. |

## HTTP endpoints and observability

### FHIR terminology endpoints

| Path | Release | Notes |
| --- | --- | --- |
| `/r3`, `/tx/r3` | FHIR R3 (`3.0.2`) | Trailing slash optional (`GET /r3` redirects `301` to `/r3/`). |
| `/r4`, `/tx/r4` | FHIR R4 (`4.0.1`) | Primary R4 endpoint and Publisher alias. |
| `/r5`, `/tx/r5` | FHIR R5 (`5.0.0`) | Primary R5 endpoint and Publisher alias. |
| `/r6`, `/tx/r6` | FHIR R6 (`6.0.0-ballot3`) | Primary R6 endpoint and Publisher alias. |
| `/VCL?vcl=...` | Cross-release | Compiles a ValueSet Compose Language (VCL) expression to a FHIR `ValueSet`. |

### Operational endpoints

Operational routes are served at the root and never shadow FHIR routes (`/r3`, `/r4`, `/r5`, `/r6`, `/tx/*`, `/VCL`). All operational responses include `Cache-Control: no-store`.

| Endpoint | Content-Type | Purpose |
| --- | --- | --- |
| `GET /healthz` | `application/json; charset=utf-8` | **Liveness probe.** Always returns HTTP `200` with `{"status":"ok","service":"fhirsmith-next","version":"...","uptimeSeconds":...}`. Never blocks on the terminology worker pool or SQLite. |
| `GET /readyz` | `application/json; charset=utf-8` | **Readiness probe.** Returns HTTP `200` (`status: "ready"`) once R3/R4/R5/R6 catalogs are loaded, including `releases`, `endpoints`, `uptimeSeconds`, `reloads`, and `lastReloadUnixSeconds`. Flips to HTTP `503` (`status: "not_ready"`) as soon as graceful shutdown (`SIGTERM`/`SIGINT`) begins draining connections. |
| `GET /metrics` | `text/plain; version=0.0.4; charset=utf-8` | **Prometheus scrape endpoint.** Exposes process liveness/readiness, uptime, in-flight requests, active worker threads, request counts by `release` / `operation` / `status_class`, SIGHUP reload counts & timestamp, and `$closure` metrics when enabled. |
| `GET /metrics/closure` | `application/json; charset=utf-8` | Existing JSON summary of `$closure` totals (`tables`, `concepts`, `entries`, `bytes`, `retentionDays`). Registered when `closure.enabled` is `true`. |
| `GET /metrics/answer-reuse` | `application/json; charset=utf-8` | JSON report of per-layer answer-reuse switches and hit/miss/store/eviction/bypass counts. |

Prometheus metrics exposed at `GET /metrics`:

| Metric | Type | Labels / Description |
| --- | --- | --- |
| `fhirsmith_up` | `gauge` | `1` while the HTTP process is alive. |
| `fhirsmith_ready` | `gauge` | `1` while ready to serve traffic; `0` during shutdown drain. |
| `fhirsmith_uptime_seconds` | `gauge` | Seconds since the HTTP router initialized. |
| `fhirsmith_http_requests_in_flight` | `gauge` | FHIR HTTP requests currently in flight. |
| `fhirsmith_worker_running` | `gauge` | Jobs currently executing on the terminology worker pool. |
| `fhirsmith_http_requests_total` | `counter` | Completed FHIR HTTP requests by `release` (`r3`/`r4`/`r5`/`r6`), bounded `operation` (`root`, `metadata`, `versions`, `cache-control`, `closure`, `search`, `read`, `expand`, `validate-code`, `batch-validate-code`, `lookup`, `subsumes`, `translate`, `compare`, `preflight`, `other`), and `status_class` (`1xx`–`5xx`). |
| `fhirsmith_reload_total` | `counter` | Total successful `SIGHUP` catalog reloads. |
| `fhirsmith_reload_errors_total` | `counter` | Total failed `SIGHUP` catalog reload attempts. |
| `fhirsmith_last_reload_timestamp_seconds` | `gauge` | Unix timestamp (seconds) of the last successful `SIGHUP` reload (`0` if never reloaded). |
| `fhirsmith_closure_enabled` | `gauge` | `1` if `$closure` is enabled, `0` otherwise. |
| `fhirsmith_closure_tables` | `gauge` | Active `$closure` tables (emitted when `$closure` is enabled). |
| `fhirsmith_closure_concepts` | `gauge` | Total concepts across `$closure` tables (emitted when `$closure` is enabled). |
| `fhirsmith_closure_entries` | `gauge` | Total subsumption entries across `$closure` tables (emitted when `$closure` is enabled). |
| `fhirsmith_closure_database_bytes` | `gauge` | Size of the `$closure` SQLite file + WAL in bytes (emitted for file-backed `$closure` DBs). |

## Live hot-reload (`SIGHUP`) and graceful shutdown (`SIGTERM`/`SIGINT`)

On Unix systems, `fhirsmith-next` supports zero-downtime catalog reloads via `SIGHUP` (e.g. `systemctl reload fhirsmith-next` or `kill -HUP <pid>`):

1. Prepare new immutable edition/package files under new versioned paths (never overwrite an open SQLite edition file in place).
2. Atomically replace the manifest file (`mv manifest.json.tmp manifest.json`).
3. Send `SIGHUP` to the server.

During reload:
- The manifest is loaded, SHA-256 digests are verified, and fresh `TerminologyCapabilities` documents are pre-warmed off the request path.
- R3, R4, and R5 catalogs swap atomically; in-flight requests finish cleanly against the previous generation.
- Duplicate `SIGHUP` signals while a reload is already running are ignored.
- If loading or digest verification fails, the active catalogs remain untouched and `fhirsmith_reload_errors_total` increments.
- Two seconds after a successful swap, jemalloc purges offered pages back to the OS so RSS does not remain elevated.
- Socket binding (`listen`), worker/queue sizing, `session_db`, and `closure` database settings require a process restart; editions, packages, defaults, supplements, and `ecosystem` settings take effect on reload.

On `SIGTERM` or `SIGINT`, the server immediately flips `/readyz` to `503`, stops accepting new connections, and waits for open requests to finish before exiting.

## Container deployment (Docker)

The multi-stage [Dockerfile](Dockerfile) builds both `fhirsmith-next` and `tx-import` on Debian Bookworm using bundled SQLite with `.cargo/config.toml` jemalloc tuning, then installs them into a minimal `debian:bookworm-slim` runtime image running as non-root user `fhirsmith` (UID/GID `10001`) with a built-in `HEALTHCHECK` against `/healthz`.

```sh
# Build the image
docker build -f crates/fhirsmith-next/Dockerfile -t fhirsmith-next:local .  # from the workspace root

# Quick smoke run using the image's built-in minimal manifest
docker run --rm -p 19730:19730 fhirsmith-next:local

# Production run with read-only config/data and a writable state volume
docker run -d --name fhirsmith-next \
  -p 127.0.0.1:19730:19730 \
  -v /etc/fhirsmith:/etc/fhirsmith:ro \
  -v /usr/share/fhirsmith:/usr/share/fhirsmith:ro \
  -v fhirsmith-state:/var/lib/fhirsmith \
  --read-only \
  --tmpfs /tmp:noexec,nosuid,size=64m \
  fhirsmith-next:local \
  --manifest /etc/fhirsmith/manifest.json

# Trigger a live catalog reload without restarting the container
docker kill --signal=HUP fhirsmith-next

# Run tx-import from the same image
docker run --rm --entrypoint /usr/local/bin/tx-import \
  -v /usr/share/fhirsmith:/data \
  fhirsmith-next:local --help
```

Set `-e FHIRSMITH_HEALTH_URL=http://127.0.0.1:<port>/healthz` if your manifest binds a port other than `19730`. Ensure host bind-mounted `/etc/fhirsmith` and `/usr/share/fhirsmith` directories and files (including extracted FHIR packages) are readable by UID/GID `10001` (`chmod -R a+rX` or `chown 10001:10001`).

## Systemd deployment

A hardened systemd unit is provided in [deploy/fhirsmith-next.service](deploy/fhirsmith-next.service) alongside a complete reference manifest in [deploy/manifest.example.json](deploy/manifest.example.json):

```sh
# Create system user and directories
sudo useradd --system --home-dir /var/lib/fhirsmith --shell /usr/sbin/nologin fhirsmith
sudo install -d -o root -g root -m 0755 /etc/fhirsmith /usr/share/fhirsmith
sudo install -d -o fhirsmith -g fhirsmith -m 0750 /var/lib/fhirsmith

# Install binaries, example manifest, and service unit
sudo install -m 0755 target/release/fhirsmith-next target/release/tx-import /usr/local/bin/
sudo install -m 0644 deploy/manifest.example.json /etc/fhirsmith/manifest.json
sudo install -m 0644 deploy/fhirsmith-next.service /etc/systemd/system/fhirsmith-next.service

# Pre-build the package store (optional, speeds up first boot)
sudo -u fhirsmith /usr/local/bin/fhirsmith-next --manifest /etc/fhirsmith/manifest.json --build-package-store

# Enable, start, and reload on manifest updates
sudo systemctl daemon-reload
sudo systemctl enable --now fhirsmith-next
sudo systemctl reload fhirsmith-next
```

The unit runs as unprivileged user `fhirsmith` with `ProtectSystem=strict`, `ProtectHome=true`, `NoNewPrivileges=true`, `MemoryDenyWriteExecute=true`, `CapabilityBoundingSet=`, `ReadOnlyPaths=/etc/fhirsmith /usr/share/fhirsmith`, `StateDirectory=fhirsmith` (`/var/lib/fhirsmith`), and `ExecReload=/bin/kill -HUP $MAINPID`. Place optional environment overrides in `/etc/default/fhirsmith-next`.

When running behind a TLS-terminating reverse proxy (Caddy, nginx, Envoy), set `public_base_url` to the external R4 base (e.g. `https://tx.example.org/r4`) and `trust_proxy_headers: true` if per-client rate limiting (`max_costly_per_client`) should key on the proxy-appended `X-Forwarded-For` entry.

## `tx-import` workflow (syncing and converting editions)

`tx-import` converts FHIRsmith source databases/caches into `tx-terminology/1` (round-4 `fhir-reading` revision) edition files and can bootstrap a complete terminology directory from a FHIRsmith syndication feed, `library.yml`, or `config.json`.

### Sync from an Atom syndication feed, `library.yml`, or `config.json`

```sh
# Preview what will be downloaded and converted
tx-import sync --feed https://tx.fhir.org/syndication --out /usr/share/fhirsmith --dry-run

# Download, convert, and generate a ready-to-run manifest.json
tx-import sync \
  --feed https://tx.fhir.org/syndication \
  --r5-feed https://tx.fhir.org/r5/syndication \
  --out /usr/share/fhirsmith \
  --cache-dir /var/cache/tx-sources \
  --listen 127.0.0.1:19730 \
  --public-base-url https://tx.example.org/r4

# Or sync from a local FHIRsmith library.yml or config.json
tx-import sync --library /path/to/tx.fhir.org.yml --out /usr/share/fhirsmith
tx-import sync --config /path/to/fhirsmith/config.json --out /usr/share/fhirsmith
```

Common `sync` options: `--only snomed,loinc,rxnorm,ndc,icd11,omop,unii,cpt`, `--skip-packages`, `--all-archived`, `--delete-sources`, `--upstream-order`, `--allow-http`, `--dry-run`.

### Convert and maintain individual edition files

```sh
# Convert a single terminology source into tx-terminology/1
tx-import convert snomed /path/to/snomed_intl.cache /usr/share/fhirsmith/editions/sct-intl.db
tx-import convert loinc  /path/to/Loinc_2.83.db     /usr/share/fhirsmith/editions/loinc-2.83.db
tx-import convert rxnorm /path/to/rxnorm.db         /usr/share/fhirsmith/editions/rxnorm.db
tx-import convert ndc    /path/to/ndc.db            /usr/share/fhirsmith/editions/ndc.db
tx-import convert icd11  /path/to/icd11.db          /usr/share/fhirsmith/editions/ --systems mms,icf,foundation
tx-import convert omop   /path/to/omop.db           /usr/share/fhirsmith/editions/omop.db
tx-import convert unii   /path/to/unii.db           /usr/share/fhirsmith/editions/unii.db
tx-import convert cpt    /path/to/CodeSystem-cpt-2023.db /usr/share/fhirsmith/editions/cpt-2023.db

# Verify, upgrade (round-3 -> round-4 fhir-reading), rebuild derived tables, reindex, or diff two editions
tx-import verify   /usr/share/fhirsmith/editions/sct-intl.db
tx-import upgrade  old-r3.db new-r4.db
tx-import rebuild  edited.db rebuilt.db
tx-import reindex  /usr/share/fhirsmith/editions/sct-intl.db
tx-import compare-editions old.db new.db
```

## Using with the HL7 FHIR Validator

Point the HL7 Java validator (`validator_cli.jar`) directly at `/r3`, `/r4`, or `/r5` via `-tx`:

```sh
# Against a TLS-terminated production endpoint
java -jar validator_cli.jar -version 4.0.1 -tx https://tx.example.org/r4 patient.json observation.json
java -jar validator_cli.jar -version 5.0.0 -tx https://tx.example.org/r5 observation-r5.json

# Against a local plaintext HTTP instance (validator 7.0.5+ requires opting out of HTTPS-only SSRF checks)
printf '{"ssrfProtectionEnabled":false}\n' > /tmp/validator-local.json
java -Dfhir.settings.path=/tmp/validator-local.json -jar validator_cli.jar \
  -version 4.0.1 -tx http://127.0.0.1:19730/r4 -txLog /tmp/tx.log patient.json observation.json
```

## Shadow-diff proxy (`tx-shadow`)

`tx-shadow` is a production/CI shadow-diff HTTP proxy for validating parity between a primary FHIR terminology server (for example JS FHIRsmith or `tx.fhir.org`) and a shadow candidate (`fhirsmith-next`) on live or replayed traffic without affecting client latency or availability.

Incoming requests (`GET`, `POST`, query strings, headers including `Accept`, `Content-Type`, `Accept-Language`, and `X-Cache-Id`, and bodies up to `--max-body-bytes`) are forwarded synchronously to `--primary` and returned untouched. A copy is enqueued via a non-blocking bounded channel (`--queue-capacity`) and concurrency semaphore (`--max-in-flight`) to `--shadow` with `--shadow-timeout-ms`; slow, failing, or backpressured shadow traffic never blocks primary responses or grows memory unboundedly (excess shadow tasks drop immediately and increment `shadow_dropped_total`).

### Building and running

```sh
cargo build --release --locked -p fhirsmith-next --bin tx-shadow

# Shadow live traffic from JS FHIRsmith (:3000) to fhirsmith-next (:19730)
target/release/tx-shadow \
  --listen 127.0.0.1:19740 \
  --primary http://127.0.0.1:3000 \
  --shadow http://127.0.0.1:19730 \
  --max-in-flight 32 \
  --queue-capacity 256 \
  --shadow-timeout-ms 5000 \
  --ignore-metadata \
  --diff-log /var/log/fhirsmith/shadow-diffs.ndjson
```

### CLI flags

| Flag | Default | Behavior |
| --- | --- | --- |
| `--primary URL` | *(required)* | Upstream primary FHIR terminology base URL (`http` or `https`). |
| `--shadow URL` | *(required)* | Upstream shadow FHIR terminology base URL (`http` or `https`). |
| `--listen ADDR` | `127.0.0.1:19740` | Socket bind address (`IP:port`). |
| `--max-in-flight N` | `32` | Maximum concurrent in-flight shadow requests. |
| `--queue-capacity N` | `256` | Bounded waiting queue for shadow tasks; overflow drops shadow tasks immediately. |
| `--shadow-timeout-ms MS` | `10000` | Per-request timeout for shadow upstream calls (milliseconds). |
| `--primary-timeout-ms MS` | `60000` | Per-request timeout for primary upstream calls (milliseconds). |
| `--max-body-bytes N` | `33554432` (32 MiB) | Maximum incoming request body size (HTTP 413 beyond it) and maximum buffered shadow response body size. |
| `--diff-log PATH` | `stderr` | Append structured NDJSON diff records to `PATH` instead of `stderr`. |
| `--ignore-metadata` | `false` | Skip shadow comparison for `/metadata` endpoints (e.g. `/r4/metadata`). |
| `--snippet-bytes N` | `1024` | Maximum UTF-8 bytes kept per redacted snippet in NDJSON diff records. |

### Normalization, metrics, and NDJSON diff log format

Before comparing primary and shadow JSON **or XML** bodies, `tx-shadow` applies the same normalization discipline as `tools/gate/replay_cmp.py`: volatile fields/elements (`timestamp`, `id`, `identifier`, `meta`, `date`, `lastUpdated`, `text`, `diagnostics`) are stripped, UUIDs / loopback `host:port` values / `in N microseconds` strings are scrubbed, and `Parameters.parameter` entries (both JSON arrays and XML `<parameter>` children) are normalized order-insensitively by `name` (dropping `diagnostics` while preserving the relative order of repeated parameter names).

For stateful clients such as the HL7 FHIR Validator and IG Publisher that open terminology sessions via `$cache-control?mode=start`, `tx-shadow` maintains a bounded `primary_cache_id -> shadow_cache_id` translation table (up to 4,096 concurrent sessions with FIFO eviction) and rewrites `X-Cache-Id` headers and `cache-id` parameters on outgoing shadow requests off the primary request path so sessions shadow seamlessly across primary and shadow.

Operational endpoints (served with `Cache-Control: no-store` and never forwarded):

- `GET /shadow/healthz` — JSON liveness probe (`status`, `service`, `version`, `uptimeSeconds`, `primary`, `shadow`, `inFlight`).
- `GET /shadow/metrics` — Prometheus exposition (`text/plain; version=0.0.4; charset=utf-8`):
  - `primary_requests_total` — Total HTTP requests proxied to `--primary`.
  - `shadow_compared_total` — Shadow responses received and compared (`shadow_equal_total + shadow_diff_total{kind="status"} + shadow_diff_total{kind="body"}`).
  - `shadow_equal_total` — Shadow comparisons matching primary after normalization.
  - `shadow_diff_total{kind="status"|"body"|"shadow-error"}` — Diffs by kind.
  - `shadow_dropped_total` — Shadow tasks dropped when the bounded queue was full.
  - `shadow_errors_total` — Shadow transport, timeout, or body-limit errors.
  - `shadow_in_flight` — Gauge of currently executing shadow requests.

Each differing or failed shadow comparison appends one single-line JSON object to `--diff-log` (or `stderr`) with sensitive query parameters and `Bearer`/`Basic`/secret fields redacted and snippets capped at `--snippet-bytes`:

```json
{"ts":"2026-12-07T20:15:00.123Z","method":"POST","path":"/r4/CodeSystem/$validate-code","query":"code=123","kind":"body","primary_status":200,"shadow_status":200,"primary_ms":11,"shadow_ms":14,"diff_summary":"normalized JSON body differs at $.parameter[0].valueBoolean","primary_snippet":"...","shadow_snippet":"..."}
```

## Manifest reference

See [deploy/manifest.example.json](deploy/manifest.example.json) for a complete, schema-valid example manifest. Unknown fields in the manifest are rejected at startup (`deny_unknown_fields`).

Manifest paths are relative to the manifest directory. `editions`, `r3_resources`, `resources`, `r5_resources`, `language_registry`, `media_type_registry`, `ucum_essence`, and `ucum_common_enumeration` accept plain paths or objects with `path` and `sha256` (or `receipt` and `source_sha256` for imported receipts). Verification reads each pinned file in full at startup. Edition files are `tx-terminology/1` and carry their word index and orders; an entry with `words_sha256` or `ordinals_sha256` is refused ([FORMAT-COMPAT.md](FORMAT-COMPAT.md)). An edition entry object can also carry `id`, the id its CodeSystem is listed and read under (`CodeSystem/x-ndc`). It takes precedence over the `id` of the edition's `code_system.resource`, which takes precedence over the id for the edition's kind (`x-loinc2.83`, `x-RxNorm-03022026`, `x-cpt2023` from the converted CPT file's resource, `x-SCT-<module>-<date>`). An edition with none of these is served under `x-edition-` and a digest of its system and version. [Edition ids](docs/edition-providers.md#edition-resource-ids-task-80) The entry can also carry `name`, the `name` of that CodeSystem resource, and `lookup_name`, the `name` `$lookup` reports for its codes; each takes precedence over what the edition file says. [Edition names](docs/edition-providers.md#edition-names-and-ids-in-the-manifest-task-81)

`r3_resources` binds the R3 package view, `resources` binds the R4 package view, and `r5_resources` binds the R5 view. Identical resource inputs declared across releases share immutable indexes. Clinical editions, registry data, and worker admission limits are shared across releases. Each resource list accepts individual `ValueSet`, `CodeSystem`, and `ConceptMap` JSON files, `Bundle`s, extracted FHIR packages, or `{"vsac_snapshot": ".../latest"}` entries. A package directory loads `ValueSet-*.json`, `CodeSystem-*.json`, `ConceptMap-*.json`, and `Bundle-*.json` from its `package` directory when present. Directory digests cover all four filename classes. A resource is read and listed under `<space>-<id>`, the scheme FHIRsmith uses: the space is `core` for the release's core package (`hl7.fhir.r3.core`, `hl7.fhir.r4.core`, `hl7.fhir.r5.core`), the `space` given on the entry (`{"source": {"path": …, "sha256": …}, "space": "tho"}`, one to 32 letters, digits or dots, not `core` or `x`), and otherwise the entry's 1-based position among the entries that are neither, skipping any number given as a space. A CodeSystem without an id takes its 1-based position among the code systems of its entry. Bundled tables and edition providers use the space `x`.

The media type registry is the IANA `media-types.xml` as FHIRsmith reads it (the `registered` filter). FHIRsmith downloads it at every start and keeps its last good copy; this server reads the pinned file only. `python3 -I tools/refresh_media_types.py DIR [--manifest IN --out OUT]` downloads the registry with FHIRsmith's check (it must yield at least one type/subtype), writes it to a new `DIR/media-types-YYYYMMDD.xml`, and prints the manifest entry with its digest.

Keep edition files and their directory paths immutable while a process is running. To update editions, prepare a complete manifest using new paths and reload (`SIGHUP`) or restart against it. Mount the manifest and terminology data read-only. Use a separate writable directory for `session_db`, `closure.database`, `package_store_dir`, and `supplement_index_dir` (and their SQLite WAL files). Use the same session database to retain active sessions through restart, or `:memory:` for disposable runs. Protect the session database as client-supplied data.

| Setting | Default | Behavior |
| --- | --- | --- |
| `listen` | `127.0.0.1:19730` | Socket bind address (`IP:port`). |
| `public_base_url` | `http://{listen}/r4` | Externally reachable R4 endpoint (for example `https://example.org/terminology/r4`). Paging links, `fullUrl`, and discovery retain any proxy mount and the incoming release/alias. |
| `administrator_email` | `null` | Server administrator email reported in `TX_SPECIAL_CODE_SYSTEM_SENT` when a client sends a server-managed CodeSystem inline. |
| `special_code_systems` | `[]` | Additional CodeSystem canonical URLs clients may not upload inline. |
| `session_db` | `sessions.sqlite` | SQLite path for `$cache-control` sessions (parent directory created if needed; `:memory:` for disposable runs). |
| `session_idle_seconds` | `1800` | Successful session use and cache checks refresh the idle clock. |
| `session_max_bytes` | `64 MiB` | A session update exceeding this limit rolls back as a unit. |
| `session_max_count` | `0` (unlimited) | Maximum active sessions kept per endpoint scope (`/r3`, `/r4`, `/r5`). |
| `session_max_total_bytes` | `0` (unlimited) | Maximum total deduplicated resource bytes across all active sessions per scope. |
| `workers` | Available logical CPUs + 1 (CPUs clamped to 2–16) | Threads that run requests (minimum 2, maximum 1024). Costly requests (expansions, batches, `ValueSet/$validate-code` against supplied/costly value sets, and bodies >= 32 KiB) use at most `workers - 1` threads so lookups and single validations always have a thread. |
| `queue` | `4096` | Caps requests waiting for a worker; costly requests may take at most 1/16 of these places (256 by default). Overflow returns HTTP 503 `too-costly` with `Retry-After: 1` before body parsing. |
| `timeout_seconds` | `30` | Starts once the request body is in; includes queue wait and execution. Operators check deadlines cooperatively. |
| `max_request_bytes` | `32 MiB` | Caps a POST/PUT body (HTTP 413 beyond it). |
| `body_timeout_seconds` | `10` | A request body sending no byte for this long, or failing to maintain `body_min_bytes_per_second` on average after this window, is dropped with HTTP 408. |
| `body_min_bytes_per_second` | `65536` (64 KiB/s) | Least average rate a body must sustain after `body_timeout_seconds` (`0`: gap rule only). |
| `connection_idle_seconds` | `60` | Closes a connection that has not sent a complete request head within this duration after opening or completing its previous response. |
| `max_connections` | `0` (unlimited) | Maximum concurrent accepted TCP connections. |
| `max_body_memory_bytes` | `256 MiB` | Global byte budget for request bodies currently being read or executed (HTTP 503 with `Retry-After: 1` when exceeded). Must be >= `max_request_bytes`. |
| `max_batch_entries` | `1000` | Caps top-level `validation` entries per `$batch-validate-code` call (HTTP 413 beyond it). |
| `max_too_costly_threshold` | `100000` | Upper bound on `$expand`'s expansion size limit (`X-Too-Costly-Threshold`, `__Too-Costly-Threshold`, or default 10,000); `0` imposes no cap beyond the engine's 100,000 limit. |
| `max_costly_per_client` | `0` (disabled) | Maximum concurrent/queued costly requests per client IPv4 address or IPv6 `/64` (HTTP 429 `too-costly` with `Retry-After: 1`). |
| `trust_proxy_headers` | `false` | When `true`, per-client limits read the last `X-Forwarded-For` entry (appended by a trusted reverse proxy) instead of the TCP peer IP. |
| `package_store_dir` | `null` (in memory) | Writable directory for on-disk SQLite package stores ([docs/package-store.md](docs/package-store.md)), cutting startup time and RSS. `FHIRSMITH_PACKAGE_STORE_DIR` overrides (`off` disables). |
| `package_store_min_concepts` | Engine default | Minimum concept count for a package CodeSystem to be stored in `package_store_dir`. `FHIRSMITH_PACKAGE_STORE_MIN` overrides. |
| `supplement_index_dir` | `null` | Writable directory persisting indexes for large installed CodeSystem supplements. |
| `upload_cache_bytes` | `256 MiB` | Process-wide LRU budget for indexed uploaded session resources (evicted indexes rebuild from durable session bytes on next use). |
| `answer_reuse` | `{}` (all layers on) | Per-layer switches (`listed_ordinals`, `filter_sets`, `upload_index`). Overridden by `FHIRSMITH_ANSWER_REUSE` and `--answer-reuse`. |
| `global_supplements` | `[]` | Activates installed supplements by canonical or `canonical\|version`. Missing layers fail startup. |
| `default_code_system_versions` | `{}` | Maps a CodeSystem canonical to its installed default version. Startup rejects defaults missing from the catalog. |
| `parity` | `null` | Compatibility preset: `"match-js"` or `"spec"`. |
| `fhirsmith_expansion_order` | `false` | Emits SNOMED CT broad selections, `parent`/`child` hierarchy walks, and unfiltered RxNorm selections in FHIRsmith JS order (at the cost of sorting per request). `FHIRSMITH_EXPANSION_ORDER` overrides. |
| `errors_for_invalid_codes` | `false` | Off (matching FHIRsmith `errorsForInvalidCodes=false`): unknown codes in `$expand` produce `expansion-issue` warnings. On: HTTP 422 `_ERROR`. |
| `trace` | `"off"` | `"request"` enables `_trace=true` / `_trace=cold` execution traces ([docs/trace.md](docs/trace.md)); `"off"` treats `_trace` as an unknown parameter. `FHIRSMITH_TRACE` overrides. |
| `hgvs_validation_url` | `https://clinicaltables.nlm.nih.gov/fhir/R4/CodeSystem/hgvs/$validate-code` | Remote endpoint for HGVS reference validation; set to `null` to disable outbound HGVS calls. |
| `hgvs_max_remote_calls_per_request` | `0` (unlimited) | Maximum distinct HGVS codes one request may send to the remote validator. |
| `hgvs_max_in_flight` | `0` (unlimited) | Maximum concurrent in-flight outbound HGVS validation requests across the server. |
| `closure` | `{"enabled": false}` | `$closure` table configuration (see [`$closure`](#closure) below). |
| `ecosystem` | `null` (disabled) | Optional remote/virtual ecosystem provider delegation (see [Ecosystem delegation](#ecosystem-delegation-ecosystem) below). |

No answer is kept for a repeat: an expansion, lookup or search asked again is computed again (there is no expansion cache and no response cache). What is kept between requests is indexes and intermediate sets over the immutable catalog (`answer_reuse` layers `listed_ordinals`, `filter_sets`), the indexes of uploaded resources (`upload_index`, `upload_cache_bytes`), each edition reader's prepared statements, LOINC's language name indexes, and each endpoint's `TerminologyCapabilities`. Within one request each code's edition facts and supplement layer rows are read once and reused across the steps of that request (up to 256 codes), then dropped.

A direct page over a native disjoint selection can seek to a deep offset without retaining the preceding keys; so can a run of filter selections of one edition less the excludes that can hold its codes, combined as sets of concept IDs, and includes of different versions of one system, which share no code. Complex intersections and duplicate elimination can require a materialized selection. The current in-process fallback limits this work to 600,000 keys and returns a FHIR HTTP 422 `too-costly` issue when it exceeds that bound. As FHIRsmith, a count-only request (`count=0`) with no whole-system include is refused as too costly past 1,000,000 codes (its `walkLimit`), and a value set an exclude names is refused past 100,000 codes, as an imported one is. [Selection implementation](src/engine/expand.rs)

Send `X-Cache-Id` on subsequent calls using the `valueId` from the start response. Use `sealed=true` when opening a fixed session. Ending a session is idempotent. Checking an expired, closed or unknown session returns `valid=false` with a coded outcome, while an operation using that session returns HTTP 404. An explicit `cache-id` parameter takes precedence over the header. The database distinguishes expired and closed IDs for at least one hour after recording that state. Session writes are serialized and readers keep the resource bodies captured by their own transaction.

The server is intended for a trusted network or deployment behind a TLS-terminating proxy with request access controls. Route a session to the instance where it was started when using separate session databases.

## Ecosystem delegation (`ecosystem:`)

When a CodeSystem (or version) is not installed locally, the optional `ecosystem` block enables delegation to remote FHIR terminology servers discovered via a terminology ecosystem registry (such as `https://ecosystem.hl7.org/tx-reg` or `https://tx.fhir.org/tx-reg`).

**Disabled by default (`ecosystem: null`)** so offline and deterministic deployments make zero outbound network requests. Every outbound request sends `X-FHIRsmith-Ecosystem-Forwarded: true`, and any incoming request carrying that header skips ecosystem delegation to prevent forwarding loops.

```json
"ecosystem": {
  "enabled": true,
  "registry_url": "https://ecosystem.hl7.org/tx-reg",
  "own_url": "https://tx.example.org",
  "cache_ttl_secs": 3600,
  "timeout_ms": 15000,
  "excluded_servers": ["https://tx.example.org"],
  "excluded_patterns": ["http://example.org/internal/*"]
}
```

| Setting (aliases) | Default | Behavior |
| --- | --- | --- |
| `enabled` (`use`) | `true` (when block present) | Enables ecosystem resolution. Omit `ecosystem` or set `enabled: false` to disable. |
| `registry_url` (`registry`) | `https://ecosystem.hl7.org/tx-reg` | Base URL of the terminology ecosystem registry. Overridden by `ECOSYSTEM_REGISTRY_URL`. |
| `cache_ttl_secs` (`cacheTtlSecs`) | `3600` | TTL (seconds) for cached registry, capability, and `$lookup`/`$validate-code` answers. |
| `retry_secs` (`retrySecs`) | `300` | Cooldown (seconds) before retrying a failed registry or remote server lookup. |
| `timeout_ms` (`timeoutMs`) | `30000` | Per-request timeout for remote HTTP calls (milliseconds, max `300000`). |
| `max_cache_entries` (`maxCacheEntries`) | `10000` | Maximum cached remote `$lookup`/`$validate-code` entries (LRU eviction). |
| `max_known_entries` (`maxKnownEntries`) | `1000` | Maximum cached entries per registry/capability/search map (LRU eviction). |
| `excluded_servers` (`excludedServers`) | `[]` | Remote server URLs never delegated to (if authoritative, stops delegation). |
| `excluded_patterns` (`excludedPatterns`) | `[]` | Glob patterns (`*`) of CodeSystem URLs (or `system\|version`) never queried remotely. |
| `allow_private_addresses` (`allowPrivateAddresses`) | `false` | Permits connecting to loopback/private IPs (keep `false` in production; `true` for local tests only). |
| `api_keys` (`apiKeys`) | `{}` | Optional API keys keyed by registry `server-code`. |
| `authoritative_only` | `false` | When `true`, delegates only to `authoritative` servers from the registry (ignores `candidates`). |
| `servers` | `{}` | Optional static map of `system\|version` or `system` directly to a remote server base URL. |
| `own_url` | `null` | This server's own public base URL (automatically added to `excluded_servers` for loop prevention). |
| `server_name` | `null` | Optional informational server name. |

## `$closure`

`POST [base]/$closure` (R3, R4, and R5, sharing the same tables) is off by default: it answers 501 `not-supported` "This server does not support $closure (it has to be turned on by the administrator)" and neither the CapabilityStatement nor the TerminologyCapabilities lists it, as FHIRsmith without `modules.tx.closure`. The manifest's `closure` object turns it on; its keys are FHIRsmith's `modules.tx.closure` names in snake case:

```json
"closure": {"enabled": true, "retention_days": 30}
```

With it on, the CapabilityStatement lists the system operation `closure` (`http://hl7.org/fhir/OperationDefinition/ConceptMap-closure`) first among its system operations, TerminologyCapabilities carries `closure: {"translation": false}`, `GET $closure` is 405 (`CLOSURE_POST_ONLY`), `GET /metrics/closure` reports the JSON totals (tables, concepts, entries, database + WAL bytes, retention), and `GET /metrics` exposes matching Prometheus gauges (`fhirsmith_closure_*`). The operation behaves as FHIRsmith's `tx/workers/closure.js`: a call with a `name` and nothing else creates the table (409 if it exists, unless `reset` = true), with its configuration (`tx-resource`, `useSupplement`, `system-version`, `check-system-version`, `force-system-version`), which is kept and replayed on every later call and refused on them (400); `concept` adds codings, related by subsumption to every concept of the same code system in the table (no entries across code systems); `version` answers every entry added after that version; `dispose` = true deletes the table. The client's cache (`cache-id`, `X-Cache-Id`) is never read.

| Setting | Default | Behavior |
| --- | --- | --- |
| `enabled` | `false` | Turns `$closure` on. A database that cannot be opened stops the start. |
| `database` | `closure.db` beside `session_db` | SQLite file (WAL), relative to the manifest; `:memory:` keeps the tables in memory (tests only; with `session_db` `:memory:` this is the default). |
| `max_tables` | `1000` | Tables kept; creating one more is 422 `CLOSURE_TOO_MANY_TABLES`. |
| `max_concepts_per_table` | `10000` | 422 `CLOSURE_TOO_MANY_CONCEPTS`. A concept already in the table does not count again. |
| `max_concepts_per_request` | `1000` | `concept` parameters in one call; 422 `CLOSURE_TOO_MANY_REQUEST_CONCEPTS`, checked before the table is waited for. |
| `max_entries_per_table` | `250000` | 422 `CLOSURE_TOO_MANY_ENTRIES`. |
| `max_entries_per_request` | `50000` | Entries one call may add; 422 `CLOSURE_TOO_MANY_ENTRIES`. |
| `max_config_size` | `5242880` | Characters of the JSON of a table's configuration parameters (mostly `tx-resource`); 422 `CLOSURE_CONFIG_TOO_LARGE`, before the table is waited for. |
| `max_queue` | `10` | Calls holding or waiting for one table; one more is 429 `CLOSURE_TABLE_BUSY` at once. |
| `lock_timeout` | `60` | Seconds a call waits for its table before 429 `CLOSURE_TABLE_BUSY`. The wait is not counted against `timeout_seconds`, which starts when the call has its table. |
| `retention_days` | `0` | Tables nobody used (created, added to or resynchronised) for this many days are dropped at start and every 24 hours after; 0 keeps them until disposed of. |
| `require_uuid_names` | `false` | Table names must be UUIDs (on a public server the name is the only thing that protects a table: anyone who knows it can read, add to or reset it). |

A limit of 0 is no limit. One call on a table runs at a time, in arrival order; calls on different tables run at once. Every call's writes are one SQLite transaction, so a call that fails (an unknown code or system, a limit) writes nothing. Commits use `synchronous = NORMAL` in WAL mode. Two server processes must not share the same `database`.

Disk growth is bounded by the limits: about 35 bytes per entry and 130 bytes per concept with its display, plus up to `max_config_size` characters of configuration, so a full table is ~10–15 MB and `max_tables = 1000` is ~15 GB; size `max_tables` and `retention_days` for your disk. Protect the file as client-supplied data, like the session database.

## Operation inputs

FHIR operation POSTs use a `Parameters` resource (JSON or XML, or `application/x-www-form-urlencoded`). Supply each repeated value as its own `parameter` entry. GET accepts primitive values using their parameter names as query keys. The server maps primitive query values to FHIR JSON types and retains parameter order. The runtime checks operation-specific names in [the parameter policy](src/parameter_policy.rs).

| Scope | Parameter names and R4 wire types |
| --- | --- |
| Common resolution | `tx-resource` as `resource` with a ValueSet or CodeSystem, `useSupplement` as `valueCanonical`, `displayLanguage` and `defaultDisplayLanguage` as `valueCode`, and `system-version`, `force-system-version`, `check-system-version` and `default-valueset-version` as repeated `valueCanonical` values of the form `url\|version`. |
| Session selection | `X-Cache-Id` header or `cache-id` as `valueId`. `x-system-cache-id` is an advisory hint. |
| ValueSet expansion | `url` as `valueUri` or `valueSet` as `resource`, `valueSetVersion` as `valueString`, `filter` as `valueString`, `offset`, `count` and `limit` as `valueInteger`, `activeOnly`, `excludeNested`, `excludeNotForUI`, `includeDefinition` and `includeDesignations` as `valueBoolean`, and repeated `designation` and `property` strings. |
| Validation | The target canonical or inline resource, plus `code` as `valueCode` with optional `system`, `display` and version, `coding` as `valueCoding`, or `codeableConcept` as `valueCodeableConcept`. `activeOnly`, `abstract` and `lenient-display-validation` take `valueBoolean`. |
| CodeSystem lookup | `system` as `valueUri` and `code` as `valueCode`, or `coding` as `valueCoding`. `version` accepts `valueString`. Send repeated `property` entries for specific values. |
| Batch validation | POST one `validation` entry per operation. The entry carries a nested `Parameters` as its `resource`. The ValueSet route shares `url` and `valueSet`. The CodeSystem route shares `url`, `system`, `version` and `codeSystem`. Both routes share `tx-resource` and `lenient-display-validation`. |
| Cache control | `mode` as query string or `valueCode` with `start`, `check` or `end`. Start accepts repeated `tx-resource` entries and optional `sealed` as `valueBoolean`, defaulting to false. |

The expansion engine marks enumerable subsets of open selections with the R4 unclosed extension. `incomplete-ok`, `_incomplete`, `incomplete` and `default-canonical-version` are accepted and have no effect. Selections lacking finite candidates return a typed error. An expansion returns at most 10,000 codes. A positive integer `X-Too-Costly-Threshold` header sets that limit for one request, up to `max_too_costly_threshold` (100,000), and the `limit` parameter can lower it; `_limit` is not read. A `count` above the limit does not ask for a page: the expansion is returned whole when it is within the limit and refused as too costly when it is not. This is FHIRsmith's rule.

## Local clinical profiles and data reproduction

The [local round-one manifest](config/round-one.local.json) uses LOINC 2.83, RxNorm 03022026, SNOMED CT International 20250201 and US 20250901, ICF 2001a and the 2017a test fixture, ISO 3166 and its subdivisions, R4 core 4.0.1, R4 THO 7.5.0, the Uzbek supplement, and the registries. Generate the generic UN M49 CodeSystem from the pinned FHIRsmith data table before starting with this manifest:

```sh
python3 tools/import_m49.py \
  ../.agent-scratch/engine-pr-fixes/cut/tx/cs/cs-areacode.js \
  state/CodeSystem-m49.json
target/release/fhirsmith-next --manifest config/round-one.local.json
```

The [local replay manifest](config/replay.t1.local.json) loads 21 distinct SNOMED releases and LOINC 2.81 and 2.82 alongside the round-one editions. [SNOMED cache import](docs/history/SNOMED-CACHES.md) · [R4 transcript replay report](docs/history/REPLAY.md) · [Official ecosystem report](docs/history/ECOSYSTEM-QA.md)

The profile uses the published Danish supplement fixture from `fhir.tx.support.tests#0.1.0`:

```sh
support_dir=../.agent-scratch/fhirsmith-next/test-packages/fhir.tx.support.tests-0.1.0
mkdir -p "$support_dir"
curl -fsSL https://packages-cdn.fhir.org/web/fhir.tx.support.tests-0.1.0.tgz | \
  tar -xzO package/CodeSystem-glp-base-da.json > "$support_dir/CodeSystem-glp-base-da.json"
```

Generate the replay ISO 3166 CodeSystem from the pinned FHIRsmith country provider:

```sh
python3 tools/import_iso3166.py \
  ../.agent-scratch/engine-pr-fixes/cut/tx/cs/cs-country.js \
  state/CodeSystem-iso3166-2018.json
```

Recover ATC 2025 and CDCREC 1.3 from `fhir.tx.support#1.0.0`:

```sh
mkdir -p state
curl -fsSL https://packages-cdn.fhir.org/web/fhir.tx.support-1.0.0.tgz -o state/fhir.tx.support-1.0.0.tgz
echo 'bbaa027c03ee0ec30b25c2d5d63cbb73ab4d23166c2f49bd49f7ce1da2f36927  state/fhir.tx.support-1.0.0.tgz' | sha256sum --check --status &&
  tar -xzO -f state/fhir.tx.support-1.0.0.tgz package/CodeSystem-atc.json > state/CodeSystem-atc-2025.json &&
  tar -xzO -f state/fhir.tx.support-1.0.0.tgz package/CodeSystem-CDCREC-1.3.json > state/CodeSystem-CDCREC-1.3.json
```

### UCUM canonical filter inventory

The clinical manifests set `ucum_common_enumeration` to the SHA-256-pinned FHIR STU3 `ucum-common` resource (1,365 authored rows, 1,363 distinct codes). [FHIR STU3 source](https://hl7.org/fhir/STU3/valueset-ucum-common.html)

```sh
mkdir -p state
curl --fail --silent --show-error \
  'https://hl7.org/fhir/STU3/valueset-ucum-common.json' \
  --output state/ucum-common-stu3.json.partial &&
printf '%s  %s\n' \
  '8ae8e6aaa73dc9e86be058b8231a44a93c241c4fc345d6ab7f31a3a91803bdee' \
  'state/ucum-common-stu3.json.partial' | sha256sum --check &&
mv state/ucum-common-stu3.json.partial state/ucum-common-stu3.json
```

The server verifies the file digest at startup and extracts its UCUM codes into a shared immutable inventory for provider iteration with a `canonical = ...` filter. Point validation evaluates any submitted UCUM expression even when outside the finite inventory. [UCUM annotation rules](https://ucum.org/ucum)

### SNOMED CT names and ids as FHIRsmith gives them

By default SNOMED CT editions are listed under this server's names (`SNOMED CT International Edition`, `SNOMED CT US Edition`, …). To match FHIRsmith's names (`SCT Intl`, `SCT US`, `SNOMED CT Test Set`, etc.), rewrite a copy of the manifest without modifying edition files:

```sh
python3 tools/fhirsmith_snomed_names.py config/replay.t1.local.json -o config/replay.fhirsmith-names.json
target/release/fhirsmith-next --manifest config/replay.fhirsmith-names.json
```

[Mechanism and source](docs/edition-providers.md#edition-names-and-ids-in-the-manifest-task-81)

### Reproducing package and registry inputs

Install FHIR packages (e.g. `hl7.fhir.r3.core#3.0.2`, `hl7.fhir.r4.core#4.0.1`, `hl7.fhir.r5.core#5.0.0`, `hl7.terminology#7.5.0`, `us.nlm.vsac#0.24.0`) in the package cache referenced by the manifest (`<package-name>#<version>/package/package.json`). For API-updated VSAC, create a dated snapshot with `tools/vsac_snapshot.py` and list it as `{"vsac_snapshot": ".../latest"}` ([README](README.md#vsac-value-sets)). The package digest is SHA-256 over the concatenation of each sorted UTF-8 filename, a zero byte, and the 32-byte SHA-256 digest of that member.

```sh
python3 - hl7.fhir.r4.core-4.0.1.tgz 'hl7.fhir.r4.core#4.0.1' <<'PYTHON'
import json, pathlib, sys, tarfile, tempfile

archive, identifier = sys.argv[1:]
cache = pathlib.Path.home() / ".fhir" / "packages"
cache.mkdir(parents=True, exist_ok=True)
target = cache / identifier
if target.exists():
    raise SystemExit(f"Already installed: {target}")
with tempfile.TemporaryDirectory(dir=cache) as tmp:
    stage = pathlib.Path(tmp) / "release"
    stage.mkdir()
    with tarfile.open(archive, "r:gz") as package:
        package.extractall(stage, filter="data")
    info = json.loads((stage / "package" / "package.json").read_text())
    if identifier != f"{info['name']}#{info['version']}":
        raise SystemExit("Package identity differs from the requested release")
    stage.rename(target)
PYTHON
```

CPT is converted with `tx-import convert cpt <CodeSystem-cpt-2023.db> <cpt-2023-t1.db>`. [NDC command and source editions](docs/edition-providers.md#replay-resource-inputs) · [BCP 47 CSV reproduction](src/engine/data/README.md)

### Open-domain paging

Run `python3 tools/check_open_domains.py http://127.0.0.1:19730/r4` against the replay profile. Unrestricted URI and MIME, MIME `registered=false`, MIME `base` without a finite driver, and BCP 47 `script` alone return HTTP 422 with `CODESYSTEM_NOT_ENUMERABLE`, including on count-only requests.

### Search and instance IDs across releases

CodeSystem and ValueSet searches assign one REST identity to each visible canonical URL and version. Use `_summary=true` on R3/R4/R5 CodeSystem and ValueSet searches to return release-specific summary fields tagged `SUBSETTED`, or `_summary=count` for the total alone. [R4 search summary](https://hl7.org/fhir/R4/search.html#summary) · [R5 search summary](https://hl7.org/fhir/R5/search.html#summary)

### Reproducing the R5 Publisher DICOM bindings

```bash
set -eu
release=2025.3.20250714
scratch=../.agent-scratch/fhirsmith-next/runs/r5-data
dest=state/dicom-$release
mkdir -p "$scratch" "$dest"
curl -fsSL "https://packages-cdn.fhir.org/web/fhir.dicom-$release.tgz" -o "$scratch/dicom.tgz"
printf '%s  %s\n' f101876ed4463ac7b814ba0e38c97cc2a8b15aecaee66916f4644946443ba303 "$scratch/dicom.tgz" | sha256sum -c -
tar -xzf "$scratch/dicom.tgz" -C "$dest" --strip-components=1 \
  package/CodeSystem-DCM.json \
  package/ValueSet-dicom-cid-33-Modality.json \
  package/ValueSet-dicom-cid-402-AuditActiveParticipantRoleIDCode.json
```

### Native SQLite reader and filter lifetime

Each active request exclusively leases the native readers it uses; at request completion the catalog retains idle readers (sized to `workers`) across all editions and releases. Each generation retains up to 128 immutable native predicate results, totaling at most 500,000 concept ordinals.

### HGVS reference validation

The R3, R4, and R5 endpoints recognize `http://varnomen.hgvs.org|2.0`. The manifest field `hgvs_validation_url` names the FHIR CodeSystem `$validate-code` endpoint (default `https://clinicaltables.nlm.nih.gov/fhir/R4/CodeSystem/hgvs/$validate-code`; `null` disables outbound validation and returns HTTP 503 for lookups/membership checks). The client uses TLS with certificate verification, permits plaintext HTTP only on loopback, follows no redirects, bypasses environment proxies, enforces a 5-second timeout shortened by the caller's deadline, and caps response JSON at 64 KiB. Use `hgvs_max_remote_calls_per_request` and `hgvs_max_in_flight` to bound outbound concurrency.

### VCL

`GET /VCL?vcl={expression}` compiles a ValueSet Compose Language expression to a FHIR `ValueSet`, and ValueSet URLs of the form `http://fhir.org/VCL?v1={percent-encoded expression}` can be expanded and validated against on `/r3`, `/r4`, and `/r5`. Expressions up to 10,000 UTF-16 code units and 100 levels of bracket nesting are supported. See [docs/vcl.md](docs/vcl.md).

```sh
curl -fsS 'http://127.0.0.1:19730/VCL?vcl=(http://loinc.org)COMPONENT=LP14635-4'
curl -fsS 'http://127.0.0.1:19730/r4/ValueSet/$expand?url=http%3A%2F%2Ffhir.org%2FVCL%3Fv1%3D%2528http%253A%252F%252Floinc.org%2529COMPONENT%253DLP14635-4&count=5'
```

## exe.dev demo VM (2026-11-25)

VM `fhirsmith-next` (exe.dev, 2 vCPU, 6 GB, 40 GB disk, Ubuntu glibc 2.39), private unless `share set-public` is run. Layout on the VM: `~/tx/src` (source from `git archive main`, built there with `cargo build --release --locked` against the system `libsqlite3-dev`), `~/tx/bin/fhirsmith-next`, `~/tx/manifest.json`, `~/tx/data/{editions,packages,state,registries,vsac}`, `~/tx/sessions`. systemd unit `fhirsmith-next` (listens on 127.0.0.1:8001); Caddy on :8000 (`/etc/caddy/Caddyfile`, `admin off`, so `systemctl restart caddy` after edits) proxies `/r4 /r5 /tx/*` and serves `~/explorer` for everything else. The local copies of the manifest and the staging tree of symlinks are in `~/hobby/.agent-scratch/fhirsmith-next/deploy/{manifest.json,stage}`; the site is branch `next-vm` of `~/hobby/fhirsmith-explorer` (worktree `deploy/explorer-next`, `./deploy.sh`).

Use `ssh -F /dev/null -i ~/.ssh/id_exe_full -o IdentitiesOnly=yes exedev@fhirsmith-next.exe.xyz` (the default ssh config offers a different key). Update the binary: send `git archive main src tests Cargo.toml Cargo.lock` to `~/tx/src` with no build running, build, copy to `~/tx/bin`, `sudo systemctl restart fhirsmith-next`. An edition entry given as an object (for `id`) must carry `sha256`. Measured at first start: 16 s to first answer, 3.6 GB resident with 17 editions, 11 packages and the full VSAC snapshot. Not loaded (no current-format files): UNII, OMOP, LOINC 2.77, the CPT fragment. Remove with `exe.dev rm fhirsmith-next`.
