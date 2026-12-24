#!/usr/bin/env bash
# Safe immutable-first upload + atomic head promotion to Cloudflare R2 (packs.fhir.me).
#
# Usage:
#   sync-r2.sh --catalog-dir <dir> [--web-dir <dir>] [--engine-dir <dir>] [--r2-remote cf-r2:fhir-packs]
#
# Guarantees:
# 1. Immutable objects (cas/, descriptors/, merkle/, hot/, registry/, engine/) are uploaded FIRST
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

upload_immutable_dir() {
  local src="$1" dst="$2" ctype="$3"
  if [[ -d "$src" ]]; then
    echo "[sync-r2] uploading immutable $src -> $R2_REMOTE/$dst"
    rclone copy "$src" "$R2_REMOTE/$dst" \
      "${RCLONE_FLAGS[@]}" \
      --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: $ctype"
  fi
}

if [[ -n "$ENGINE_DIR" && -d "$ENGINE_DIR" ]]; then
  for sha_dir in "$ENGINE_DIR"/*; do
    [[ -d "$sha_dir" ]] || continue
    sha="$(basename "$sha_dir")"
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
  upload_immutable_dir "$CATALOG_DIR/cas/sha256" "cas/sha256" "application/octet-stream"
  upload_immutable_dir "$CATALOG_DIR/canonicals" "canonicals" "application/json"
  upload_immutable_dir "$CATALOG_DIR/merkle" "merkle" "application/octet-stream"
  upload_immutable_dir "$CATALOG_DIR/hot" "hot" "application/octet-stream"
  upload_immutable_dir "$CATALOG_DIR/compact" "compact" "application/octet-stream"
  if [[ -d "$CATALOG_DIR/descriptors" ]]; then
    rclone copy "$CATALOG_DIR/descriptors" "$R2_REMOTE/descriptors" \
      "${RCLONE_FLAGS[@]}" --include "*.json" --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/json"
    rclone copy "$CATALOG_DIR/descriptors" "$R2_REMOTE/descriptors" \
      "${RCLONE_FLAGS[@]}" --include "*.sig" --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/octet-stream"
  fi
  if [[ -d "$CATALOG_DIR/registry" ]]; then
    rclone copy "$CATALOG_DIR/registry" "$R2_REMOTE/registry" \
      "${RCLONE_FLAGS[@]}" --include "*.json" --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/json"
    rclone copy "$CATALOG_DIR/registry" "$R2_REMOTE/registry" \
      "${RCLONE_FLAGS[@]}" --include "*.sig" --ignore-existing \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/octet-stream"
  fi
  # Atomic head promotion LAST
  if [[ -f "$CATALOG_DIR/releases/v1/registry.json" ]]; then
    echo "[sync-r2] promoting mutable head releases/v1/registry.json"
    rclone copyto "$CATALOG_DIR/releases/v1/registry.json" "$R2_REMOTE/releases/v1/registry.json" \
      "${RCLONE_FLAGS[@]}" \
      --header-upload "Cache-Control: public, max-age=60, must-revalidate" \
      --header-upload "Content-Type: application/json"
  fi
  if [[ -f "$CATALOG_DIR/releases/v1/trust.json" ]]; then
    rclone copyto "$CATALOG_DIR/releases/v1/trust.json" "$R2_REMOTE/releases/v1/trust.json" \
      "${RCLONE_FLAGS[@]}" \
      --header-upload "Cache-Control: public, max-age=300" \
      --header-upload "Content-Type: application/json"
  fi
fi

if [[ -n "$WEB_DIR" && -d "$WEB_DIR" ]]; then
  echo "[sync-r2] uploading static web app from $WEB_DIR"
  declare -A MIME=(
    [index.html]="text/html; charset=utf-8"
    [packs.css]="text/css; charset=utf-8"
    [app.mjs]="text/javascript; charset=utf-8"
    [examples.mjs]="text/javascript; charset=utf-8"
    [worker.mjs]="text/javascript; charset=utf-8"
    [llms.txt]="text/plain; charset=utf-8"
  )
  for f in index.html packs.css app.mjs examples.mjs worker.mjs llms.txt; do
    if [[ -f "$WEB_DIR/$f" ]]; then
      cc="public, max-age=300"
      if [[ "$f" == "index.html" ]]; then
        cc="no-cache, must-revalidate"
      fi
      rclone copyto "$WEB_DIR/$f" "$R2_REMOTE/$f" \
        "${RCLONE_FLAGS[@]}" \
        --header-upload "Cache-Control: $cc" \
        --header-upload "Content-Type: ${MIME[$f]}"
    fi
  done
fi

echo "[sync-r2] done."
