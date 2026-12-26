# fhirpack — Unified Rust FHIR Validator, Terminology Server & Static Packs

Live static demo & pack host: **[https://packs.fhir.me/](https://packs.fhir.me/)**  
LLM / multi-language embedding guide: **[https://packs.fhir.me/llms.txt](https://packs.fhir.me/llms.txt)**

`fhirpack` is a unified Rust FHIR monorepo bringing together a standalone FHIR validator (`fhir-validator`), a full clinical terminology server (`fhirsmith-next`), a native CLI and local HTTP server (`fhirpack`), and a static-pack toolchain that compiles FHIR Implementation Guides and terminology editions into **cryptographically verified, content-addressed SQLite leaves** served purely from static object storage (Cloudflare R2, `$0` egress) and runnable in the browser, Node.js, Python, Go, or Rust via a single generic SHA-256-pinned WebAssembly engine (`fhir-validator.wasm`).

## Architecture Highlights

- **One generic WASM engine (`fhir-validator.wasm`)**: ABI 3, zero WASI, 6 `"env"` host imports (`read_at`, `read_pair`, `now_ms`, `sleep_us`, `random_fill`, `tz_offset`). Contains structural FHIR validation (`fhir-validator`), full terminology evaluation (`fhirsmith-next` — SNOMED ECL/SCG, LOINC filters, RxNorm, UCUM, BCP-47, MIME), SQLite 3.55.0 with a verified read-only block VFS, Ed25519 + BLAKE3 Merkle verification (`pack-trust`), and the deterministic multi-IG composer (`pack-compose`).
- **Two immutable SQLite schemas**:
  - `fhir-pkg-leaf/v1` — per-package FHIR IG leaves with hot-before-cold layout and a front-of-file `compose_graph` projection.
  - `tx-terminology/1` — byte-for-byte unmodified SQLite terminology editions straight from `tx.fhir.me` (SNOMED CT, LOINC, RxNorm, ICD-11, NDC, CPT, UNII, OMOP).
- **Client-side deterministic composition**: Users select any combination of published HL7 IGs (`#latest`, `#current`, `3.3.x`, or exact versions) and terminology editions. The WASM engine resolves the dependency graph and scoped canonical routes locally from the signed `fhir-registry/1` snapshot — zero server-side composer or combinatorial lock matrix required.
- **Zero-egress static hosting + automated daily publishing**:
  - `.github/workflows/publish-hl7-packs.yml` runs daily at `03:17 UTC` (plus 32-shard backfill & `tx-edition-updated` dispatch) with strict separation between untrusted build jobs (no signing keys) and the protected signing/promotion job.
  - `scripts/tx-r2-sync.sh` syncs updated unmodified editions from `tx.fhir.me` directly to R2 and triggers registry promotion.

## Repository Layout

```
crates/
  fhir-validator/ # Pure-Rust FHIR validator core (R2–R6, native & WASM)
  fhirsmith-next/ # Terminology engine, tx.fhir.me server, ecl-compile, tx-import and tx-fuzz
  pack-trust/     # Pure-Rust wasm32-clean Ed25519, SHA-256, BLAKE3 Merkle & registry/lock verifier
  pack-compose/   # Pure-Rust wasm32-clean deterministic multi-IG composer (shared by WASM & CLI)
  pack-builder/   # Pure-Rust leaf compiler, composer, registry generator, HL7 feed-sync & signer
  fhir-engine/    # Shared validation, native generations and verified disk/SQZ backends
  fhir-project/   # Native project resolution, lock, transport and installation
  wasm-runner/    # ABI 3 cdylib
  fhirpack-cli/   # Standalone native Rust CLI & local HTTP server (`fhirpack pull/plan/validate/serve`)
web/              # Static web app hosted at https://packs.fhir.me/ (including llms.txt)
cli/              # Zero-dependency Node 22+ @fhir-me/packs SDK & fhirpack CLI
scripts/          # build-wasm.sh, sync-r2.sh, tx-r2-sync.sh
docs/             # UNIFIED-STATIC-PACKS-DESIGN.md, COMPOSABLE-PACK-SPEC.md
```

## Quick Start

### Native projects

Build once with `cargo build --locked --release -p fhirpack-cli` and put `target/release/fhirpack` on your PATH. Save this as `fhir.toml` in a new directory.

```toml
format = 1
release = "R4"
roots = ["hl7.fhir.uv.ips#2.0.1"]
language = "en"
clock = 1750000000

[serve]
listen = "127.0.0.1:8080"
workers = 2
queue = 64
network = "deny"
```

```sh
fhirpack sync
printf '%s\n' '{"resourceType":"Patient","id":"example","active":true}' > patient.json
fhirpack validate patient.json
fhirpack serve
# In a second shell
curl -i -H 'Content-Type: application/fhir+json' --data-binary @patient.json \
  'http://127.0.0.1:8080/r4/Patient/$validate'
curl 'http://127.0.0.1:8080/tx/metadata'
```

Commit `fhir.toml` and `fhir.lock`. Keep `.fhir/` out of Git.

Projects default to `.fhir/` beside `fhir.toml`. One-shot targets use `$XDG_CACHE_HOME/fhirpack` or `~/.cache/fhirpack`. The `--cache DIR` option overrides `FHIRPACK_CACHE`, which overrides either default. Use the same override for sync, validation, serving and export. Export always writes a self-contained `.fhir/` inside the bundle. Unset `FHIRPACK_CACHE` and omit `--cache` when restoring it.

The first sync resolves dependencies and installs complete, verified SQLite files. Allow space for encoded SQZ, decoded SQLite and staging. Project validation and serving use only installed files. The release, language, ordered roots, sources and fixed validation clock belong to the composition. Without `clock`, resolution pins the current Unix time. Signature expiry always uses wall time.

- `fhirpack validate patient.json` prints an OperationOutcome to stdout and a JSON summary to stderr. Add `--verbose` to include all static gaps alongside the runtime gaps.
- `fhirpack resolve` writes a new lock. `fhirpack hydrate` installs its pinned objects. `sync` reuses a lock by default. Use `sync --update` to refresh moving selectors or recompile changed inputs.
- `--locked` requires existing pins, `--offline` forbids network access, and `sync --frozen` verifies an installed project without downloading, compiling or writing it. `serve` defaults to frozen. Send SIGHUP after a successful sync to replace the generation. Changes to the listener, release, process clock or pool size require a restart.
- `fhirpack export airgap` writes a relocatable directory with intent, lock, signed evidence and verified databases. Copy it and the compatible executable. Run `fhirpack validate --from airgap --frozen -i patient.json` or `fhirpack serve --from airgap`. Provision any custom trust root separately using `--trust-store`. For historical signed snapshots use explicit `--archival` with exact published roots and no CI dependencies. This mode reports evidence age and never updates live trust watermarks.
- `GET /health`, `/healthz`, `/readyz` and `/metrics` report service state. POST JSON, XML or JSON Parameters to `/$validate` or `/Patient/$validate`, optionally prefixed by the project release. For XML, send the resource directly with `profile` and `language` in the query. XML `Parameters` returns HTTP 400. Set `Accept: application/fhir+xml` for an XML OperationOutcome. Inspect `X-FHIR-Valid` and `X-FHIR-Complete` independently. TX operations use the same catalog under the release endpoint and `/tx`. Session and closure data in the CLI are in memory.
- `fhirpack serve --ig hl7.fhir.r4.core#4.0.1 --offline --cache ./my-packs` creates an ephemeral disk generation from cached SQZ. One-shot `validate ips patient.json` retains seekable operation.

For a private guide add its exact coordinate to `roots` and declare the source. Relative paths resolve beside the TOML file. Examples of optional source declarations follow.

```toml
[sources]
packs = "https://packs.fhir.me"
npm = "https://packages.fhir.org"
default = "packs"

[packages."example.lab#1.0.0"]
path = "./ig/package" # or a compiled package .sqlite

[packages."example.other#1.0.0"]
source = "npm"
archive = "imports/example.other.tgz" # omit for an exact npm download

[editions.loinc]
source = "packs"
version = "2.83"
```

Use `path` for an edition database, or `source` with an immutable HTTPS URL and `sha256`. A package `sha256` pins the archive, directory tree or compiled input. Treat local builds and first-use npm pins as project-controlled inputs. Review changes to their lock before trusting them. Signed registry exports retain the original envelope. Mixed compositions carry a local graph and individual digests. Use `fhirpack pack-build ./ig --output ./compiled` with `./ig/package/package.json`. `fhirpack import manifest.json` prints TOML for legacy package directories, editions and listener settings. Unsupported deployment overrides fail conversion. The standalone FHIRsmith server still handles its full manifest.

### Native Rust CLI & Local HTTP Server (`fhirpack`)

A single standalone binary shares the exact same verified `FHIRSQZ2` packs, trust store, and cache layout as `packs.fhir.me` and `fhirpack.mjs` — with no Node runtime and no external terminology server daemon:

```bash
cargo build --locked --release -p fhirpack-cli

# Pull an IG + clinical editions once for 100% offline use (~0.5–0.8s cold, ~40ms warm IPS)
./target/release/fhirpack pull hl7.fhir.uv.ips#2.0.0 --editions sct-us,loinc,rxnorm --cache ./my-packs

# One-shot, multi-file batch, NDJSON streaming, or direct $validate-code offline
./target/release/fhirpack validate hl7.fhir.uv.ips#2.0.0 --editions sct-us,loinc,rxnorm \
  --profile http://hl7.org/fhir/uv/ips/StructureDefinition/Bundle-uv-ips \
  --cache ./my-packs --offline bundle.json
./target/release/fhirpack validate hl7.fhir.uv.ips#2.0.0 --editions sct-us,loinc,rxnorm \
  --cache ./my-packs --offline --system http://snomed.info/sct --code 22298006

# Local resident HTTP server (/$validate, /{Type}/$validate, /r4/ & /tx/ terminology ops)
./target/release/fhirpack serve hl7.fhir.uv.ips#2.0.0 --editions sct-us,loinc,rxnorm \
  --cache ./my-packs --offline --workers 2 --bind 127.0.0.1:8080
```

### CLI (Node 22+)

```bash
node cli/bin/fhirpack.mjs plan us-core --editions sct-us,loinc,rxnorm
node cli/bin/fhirpack.mjs validate au-core --range --example au-core-patient
node cli/bin/fhirpack.mjs pull ips --offline --out ips.fhirpack
```

### Monorepo architecture and build commands

All Rust packages share the root `Cargo.lock` and `target/`. The native
server and pack tools use bundled SQLite. The WASM runner uses the same rusqlite
version with the wasm32 backend. Build it separately to keep native features out
of the browser engine.

From the repository root, use stable Rust with edition 2024 support, a C toolchain,
Clang with wasm-ld, Node.js 22+ and Brotli.

```bash
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
rustup target add wasm32-unknown-unknown
cargo build --locked --release -p fhirpack-cli
cargo build --locked --release -p fhirsmith-next --bin fhirsmith-next
cargo build --locked --release -p pack-builder
cargo build --locked --release -p pack-trust --bin pack-verify
cargo build --locked --release -p tx-import -p tx-fuzz
bash scripts/build-wasm.sh dist/engine
cargo test --locked -p pack-trust -p pack-compose -p pack-builder -p fhir-project -p fhir-engine -p fhir-wasm-sqlite-runner -p fhirpack-cli -p ecl-compile
cargo test --locked -p fhirsmith-next --lib
cargo test --locked -p fhir-validator --lib
```

Native executables land in `target/release/`. The engine and its Brotli copy land in
`dist/engine/<sha256>/`. `crates/fhir-validator` tracks the upstream `fhir-validator-rs`
engine directly inside the workspace (keeping profiles at the workspace root and the
runner's validator default features disabled).

Root commands default to the packages under `crates/`. `crates/fhir-validator` includes
its full library unit test suite (`cargo test -p fhir-validator --lib`) while excluding
the external Java-oracle CLI fixtures under `tests/`.

### GitHub Actions Secrets (`production-publish` environment)

Configure these repository/environment secrets before enabling live publishing:
- `R2_ACCESS_KEY_ID` — Cloudflare R2 S3 access key
- `R2_SECRET_ACCESS_KEY` — Cloudflare R2 S3 secret key
- `R2_ENDPOINT` — `https://<account-id>.r2.cloudflarestorage.com`
- `R2_BUCKET` — `fhir-packs`
- `PACK_LEAF_SIGN_KEY_HEX` — 64-hex Ed25519 leaf signer seed
- `PACK_REGISTRY_SIGN_KEY_HEX` — 64-hex Ed25519 registry signer seed

## Design Documentation

- [Unified Static FHIR Packs Design](docs/UNIFIED-STATIC-PACKS-DESIGN.md)
- [Composable Pack Specification](docs/COMPOSABLE-PACK-SPEC.md)
