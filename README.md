# fhir-packs — Unified Static FHIR Validation Packs

Live static demo & pack host: **[https://packs.fhir.me/](https://packs.fhir.me/)**  
LLM / multi-language embedding guide: **[https://packs.fhir.me/llms.txt](https://packs.fhir.me/llms.txt)**

`fhir-packs` compiles FHIR Implementation Guides and clinical terminology editions into **cryptographically verified, content-addressed SQLite leaves** served purely from static object storage (Cloudflare R2, `\$0` egress) and validated locally in the browser, Node.js, Python, Go, or Rust via a single generic SHA-256-pinned WebAssembly engine (`fhir-validator.wasm`).

## Architecture Highlights

- **One generic WASM engine (`fhir-validator.wasm`)**: `3.96 MiB` Brotli-9, zero WASI, 5 `"env"` host imports (`read_at`, `now_ms`, `sleep_us`, `random_fill`, `tz_offset`). Contains structural FHIR validation (`fhir-validator`), full terminology evaluation (`fhirsmith-next` — SNOMED ECL/SCG, LOINC filters, RxNorm, UCUM, BCP-47, MIME), SQLite 3.55.0 with a verified read-only block VFS, Ed25519 + BLAKE3 Merkle verification (`pack-trust`), and the deterministic multi-IG composer (`pack-compose`).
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
  fhirsmith-next/ # Terminology engine, tx.fhir.me server, ecl-compile, tx-import and tx-fuzz
  pack-trust/     # Pure-Rust wasm32-clean Ed25519, SHA-256, BLAKE3 Merkle & registry/lock verifier
  pack-compose/   # Pure-Rust wasm32-clean deterministic multi-IG composer (shared by WASM & CLI)
  pack-builder/   # Pure-Rust leaf compiler, composer, registry generator, HL7 feed-sync & signer
  wasm-runner/    # Shared verified SQZ engine (ABI 3 wasm32 + native Rust Session facade)
  fhirpack-cli/   # Standalone native Rust CLI & local HTTP server (`fhirpack pull/plan/validate/serve`)
vendor/
  fhir-validator/ # WASM-adapted FHIR validator core
web/              # Static web app hosted at https://packs.fhir.me/ (including llms.txt)
cli/              # Zero-dependency Node 22+ @fhir-me/packs SDK & fhirpack CLI
scripts/          # build-wasm.sh, sync-r2.sh, tx-r2-sync.sh
docs/             # UNIFIED-STATIC-PACKS-DESIGN.md, COMPOSABLE-PACK-SPEC.md
```

## Quick Start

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

All nine Rust packages share the root `Cargo.lock` and `target/`. The native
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
cargo test --locked -p pack-trust -p pack-compose -p pack-builder -p fhir-wasm-sqlite-runner -p fhirpack-cli -p ecl-compile
cargo test --locked -p fhirsmith-next --lib
cargo test --locked -p fhir-validator --lib
```

Native executables land in `target/release/`. The engine and its Brotli copy land in
`dist/engine/<sha256>/`. To replace the temporary `vendor/fhir-validator` member,
put the upstream package in `crates/fhir-validator`, change the root member, the
runner's path dependency and the Docker build context, then refresh the root
lockfile. Keep profiles at the workspace root and the runner's validator default
features disabled.

Root commands default to the eight packages under `crates/`. The vendored
validator includes its library tests but lacks the CLI test helpers under
`tests/support/`. Use the explicit validator library test above until the
full upstream test tree is restored.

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
