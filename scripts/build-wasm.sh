#!/usr/bin/env bash
# Reproducible opt-level=s + Brotli-9 build of the generic SHA-256-pinned fhir-validator.wasm.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${1:-$ROOT_DIR/dist/engine}"
mkdir -p "$OUT_DIR"

export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=4

echo "[build-wasm] building fhir-wasm-sqlite-runner (profile=wasm-small, target=wasm32-unknown-unknown)"
cargo build --locked -p fhir-wasm-sqlite-runner \
  --manifest-path "$ROOT_DIR/Cargo.toml" \
  --target wasm32-unknown-unknown \
  --profile wasm-small

WASM_RAW="$ROOT_DIR/target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm"
if [[ ! -f "$WASM_RAW" ]]; then
  echo "error: expected built wasm at $WASM_RAW" >&2
  exit 1
fi

if command -v wasm-opt >/dev/null; then
  optimized=$(mktemp)
  trap 'rm -f "$optimized"' EXIT
  wasm-opt -Os --enable-bulk-memory --enable-nontrapping-float-to-int \
    --enable-sign-ext --enable-multivalue --enable-reference-types \
    --strip-debug --strip-producers "$WASM_RAW" -o "$optimized"
  WASM_RAW="$optimized"
else
  echo "[build-wasm] wasm-opt unavailable, using Cargo output" >&2
fi

ENGINE_SHA="$(sha256sum "$WASM_RAW" | awk '{print $1}')"
DEST_DIR="$OUT_DIR/$ENGINE_SHA"
mkdir -p "$DEST_DIR"
install -m 644 "$WASM_RAW" "$DEST_DIR/fhir-validator.wasm"

if command -v brotli >/dev/null; then
  brotli -9 -f -k "$DEST_DIR/fhir-validator.wasm"
fi

# Verify ABI 3: zero WASI imports, exactly 6 env imports
node --input-type=module -e '
import fs from "node:fs";
const bytes = fs.readFileSync(process.argv[1]);
const mod = await WebAssembly.compile(bytes);
const imports = WebAssembly.Module.imports(mod);
const exports_ = WebAssembly.Module.exports(mod).map(e => e.name);
const bad = imports.filter(i => i.module !== "env");
const names = imports.map(i => i.name).sort();
const expected = ["now_ms", "random_fill", "read_at", "read_pair", "sleep_us", "tz_offset"];
if (bad.length || JSON.stringify(names) !== JSON.stringify(expected)) {
  console.error("ABI 3 import check FAILED:", imports);
  process.exit(1);
}
console.log(JSON.stringify({
  engineSha: process.argv[2],
  rawBytes: bytes.length,
  imports: names,
  exportCount: exports_.length
}, null, 2));
' "$DEST_DIR/fhir-validator.wasm" "$ENGINE_SHA"
