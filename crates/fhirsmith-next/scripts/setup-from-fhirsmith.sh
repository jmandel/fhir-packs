#!/usr/bin/env bash
# Easy one-command setup for fhirsmith-next from a configured or deployed FHIRsmith.
#
# Examples:
#   ./scripts/setup-from-fhirsmith.sh --feed https://tx.fhir.org/r4/syndication --out ./tx-data --upstream-order
#   ./scripts/setup-from-fhirsmith.sh --config /path/to/fhirsmith/config.json --out ./tx-data --upstream-order
#   ./scripts/setup-from-fhirsmith.sh --library /path/to/tx.fhir.org.yml --cache-dir /path/to/tc --out ./tx-data
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "[setup] Building tx-import and fhirsmith-next (release)..."
cargo build --release --locked -p tx-import -p fhirsmith-next

TX_IMPORT="$ROOT/../../target/release/tx-import"
SERVER="$ROOT/../../target/release/fhirsmith-next"

echo "[setup] Syncing sources and converting editions in pure Rust..."
"$TX_IMPORT" sync "$@"

# Extract --out DIR from args so we can pre-build the package store if manifest.json was written.
OUT_DIR=""
DRY_RUN=0
PREV=""
for arg in "$@"; do
  if [[ "$PREV" == "--out" ]]; then
    OUT_DIR="$arg"
    PREV=""
    continue
  fi
  case "$arg" in
    --out=*) OUT_DIR="${arg#--out=}" ;;
    --out)   PREV="--out" ;;
    --dry-run) DRY_RUN=1 ;;
  esac
done

if [[ "$DRY_RUN" -eq 0 && -n "$OUT_DIR" && -f "$OUT_DIR/manifest.json" ]]; then
  echo "[setup] Building package store for $OUT_DIR/manifest.json..."
  "$SERVER" --manifest "$OUT_DIR/manifest.json" --build-package-store
  echo ""
  echo "[setup] Ready! Start fhirsmith-next with:"
  echo "  $SERVER --manifest $OUT_DIR/manifest.json"
fi
