#!/usr/bin/env bash
# Safe immutable-first upload + atomic head promotion to Cloudflare R2 (packs.fhir.me).
#
# Usage:
#   sync-r2.sh --catalog-dir <dir> [--web-dir <dir>] [--engine-dir <dir>] [--r2-remote cf-r2:fhir-packs]
#
# Guarantees:
# 1. Immutable objects (sqz/, registry/, engine/) are uploaded FIRST
#    with 1-year immutable Cache-Control and verified present before head swap.
# 2. Mutable head releases/v1/registry.json is uploaded LAST (self-contained signed envelope)
#    with short TTL so readers see either the complete old or complete new generation.
set -euo pipefail

CATALOG_DIR=""
WEB_DIR=""
ENGINE_DIR=""
R2_REMOTE="${PACKS_R2_REMOTE:-cf-r2:fhir-packs}"
RCLONE_FLAGS=(--s3-no-check-bucket --transfers 16 --checkers 16)
if [[ -n "${PACKS_RCLONE_CONFIG:-}" ]]; then
  RCLONE_FLAGS+=(--config "$PACKS_RCLONE_CONFIG")
fi

while [[ $# -gt 0 ]]; do
  case "$1" in
    --catalog-dir) CATALOG_DIR="$2"; shift 2 ;;
    --web-dir) WEB_DIR="$2"; shift 2 ;;
    --engine-dir) ENGINE_DIR="$2"; shift 2 ;;
    --r2-remote) R2_REMOTE="$2"; shift 2 ;;
    *) echo "error: unknown option '$1'" >&2; exit 1 ;;
  esac
done

# Stage under original keys. Never rewrite the local signed JSON.
upload_json() (
  src="$CATALOG_DIR/$1"
  [[ -d "$src" ]] || exit 0
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  for file in "$src"/*.json; do
    [[ -f "$file" ]] || continue
    brotli -9 -c "$file" >"$tmp/${file##*/}"
  done
  rclone copy "$tmp" "$R2_REMOTE/$1" "${RCLONE_FLAGS[@]}" --ignore-existing \
    --header-upload "Cache-Control: public, max-age=31536000, immutable" \
    --header-upload "Content-Encoding: br" --header-upload "Content-Type: application/json"
)

upload_immutable_dir() {
  local src="$1" dst="$2" ctype="$3"
  if [[ -d "$src" ]]; then
    echo "[sync-r2] uploading immutable $src -> $R2_REMOTE/$dst"
    rclone copy "$src" "$R2_REMOTE/$dst" \
      "${RCLONE_FLAGS[@]}" \
      --include "$4" --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: $ctype"
  fi
}

if [[ -n "$CATALOG_DIR" && -z "$ENGINE_DIR" && -d "$CATALOG_DIR/engine" ]]; then ENGINE_DIR="$CATALOG_DIR/engine"; fi
if [[ -n "$ENGINE_DIR" && -d "$ENGINE_DIR" ]]; then
  for sha_dir in "$ENGINE_DIR"/*; do
    [[ -d "$sha_dir" ]] || continue
    sha="$(basename "$sha_dir")"
    [[ $sha =~ ^[a-f0-9]{64}$ ]] || continue
    if [[ -f "$sha_dir/fhir-validator.wasm.br" ]]; then
      echo "[sync-r2] uploading Brotli-9 engine $sha"
      rclone copyto "$sha_dir/fhir-validator.wasm.br" "$R2_REMOTE/engine/$sha/fhir-validator.wasm" \
        "${RCLONE_FLAGS[@]}" \
        --ignore-existing \
        --header-upload "Content-Type: application/wasm" \
        --header-upload "Content-Encoding: br" \
        --header-upload "Cache-Control: public, max-age=31536000, immutable"
    elif [[ -f "$sha_dir/fhir-validator.wasm" ]]; then
      rclone copyto "$sha_dir/fhir-validator.wasm" "$R2_REMOTE/engine/$sha/fhir-validator.wasm" \
        "${RCLONE_FLAGS[@]}" \
        --ignore-existing \
        --header-upload "Content-Type: application/wasm" \
        --header-upload "Cache-Control: public, max-age=31536000, immutable"
    fi
  done
fi

if [[ -n "$CATALOG_DIR" ]]; then
  [[ -d "$CATALOG_DIR/sqz" ]] || { echo 'SQZ catalog required' >&2; exit 1; }
  upload_immutable_dir "$CATALOG_DIR/sqz" "sqz" "application/octet-stream" "/*.sqz"
  upload_json canonicals
  upload_json ui
  if [[ -d "$CATALOG_DIR/registry" ]]; then
    upload_json registry
    rclone copy "$CATALOG_DIR/registry" "$R2_REMOTE/registry" \
      "${RCLONE_FLAGS[@]}" --include "*.sig" --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/octet-stream"
  fi
  if [[ -f "$CATALOG_DIR/releases/v1/trust.json" ]]; then
    rclone copyto "$CATALOG_DIR/releases/v1/trust.json" "$R2_REMOTE/releases/v1/trust.json" \
      "${RCLONE_FLAGS[@]}" \
      --header-upload "Cache-Control: public, max-age=300" \
      --header-upload "Content-Type: application/json"
  fi
fi

if [[ -n "$WEB_DIR" && -d "$WEB_DIR" ]]; then
  rclone copy "$WEB_DIR" "$R2_REMOTE" "${RCLONE_FLAGS[@]}" \
    --include '*.{html,css,mjs,js,sh,txt,pdf,svg,png,ico,woff2}' --header-upload "Cache-Control: public, max-age=0, must-revalidate"
fi
if [[ -n "$CATALOG_DIR" && -f "$CATALOG_DIR/cli/fhir-packs.tgz" ]]; then
  rclone copyto "$CATALOG_DIR/cli/fhir-packs.tgz" "$R2_REMOTE/cli/fhir-packs.tgz" "${RCLONE_FLAGS[@]}" \
    --header-upload "Content-Type: application/gzip" --header-upload "Cache-Control: public, max-age=300"
fi
if [[ -n "$CATALOG_DIR" ]]; then
  if [[ -d "$CATALOG_DIR/samples" ]]; then
    rclone copy "$CATALOG_DIR/samples" "$R2_REMOTE/samples" "${RCLONE_FLAGS[@]}" --include '*.json' \
      --header-upload "Content-Type: application/json" --header-upload "Cache-Control: public, max-age=300"
  fi
  head="$CATALOG_DIR/releases/v1/registry.json"
  payload=$(jq -er .payloadB64 "$head" | base64 -d)
  sha=$(jq -er .snapshotSha <<<"$payload")
  engine=$(jq -er .engineSha <<<"$payload")
  [[ $sha =~ ^[a-f0-9]{64}$ && $engine =~ ^[a-f0-9]{64}$ ]]
  snapshot="$CATALOG_DIR/registry/$sha.json"
  echo "$sha  $snapshot" | sha256sum -c -
  # Include referenced unchanged objects in the remote completeness check.
  list=$(mktemp)
  trap 'rm -f "$list"' EXIT
  rclone lsf "$R2_REMOTE" --recursive --files-only --format sp "${RCLONE_FLAGS[@]}" >"$list"
  for file in engine/$engine/fhir-validator.wasm registry/$sha.json registry/$sha.json.sig canonicals/$sha.json ui/$sha.json releases/v1/trust.json; do
    cut -d';' -f2- "$list" | grep -Fx "$file" >/dev/null || { echo "Missing remote $file" >&2; exit 1; }
  done
  jq -er '.artifacts[].sqz | (.sqzBytes|tostring)+";sqz/"+.sha256+".sqz"' "$snapshot" | \
    awk 'NR==FNR{seen[$0]=1;next}!($0 in seen){print "Missing or wrong size: "$0;bad=1}END{exit bad}' "$list" -
  rclone copyto "$head" "$R2_REMOTE/releases/v1/registry.json" "${RCLONE_FLAGS[@]}" \
    --header-upload "Cache-Control: public, max-age=60, must-revalidate" --header-upload "Content-Type: application/json"
fi
echo "[sync-r2] done."
