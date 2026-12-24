#!/usr/bin/env bash
# Sync unmodified sqlite-v2 terminology editions from tx.fhir.me to Cloudflare R2 (packs.fhir.me)
# and trigger the GitHub Actions registry promotion workflow.
#
# Zero Python. Requires: bash, jq, rclone, curl, pack-builder.
#
# Usage:
#   tx-r2-sync.sh [--base-dir ~/tx] [--r2-remote cf-r2:fhir-packs] [--stage-only] [--dry-run]
#
# Modes:
#   Default (staging): uploads new/changed unmodified .db + .b3tree + unsigned descriptor JSON
#                      to staging/tx/<run_id>/ and dispatches GitHub Actions `tx-edition-updated`
#                      so the protected signing job verifies, signs, promotes, and updates the registry.
#   --direct:          signs descriptors locally using $PACK_EDITION_SIGN_KEY_HEX and uploads directly
#                      to cas/sha256/, merkle/, descriptors/ (for bootstrap or manual sync).

set -euo pipefail

BASE_DIR="${TX_BASE_DIR:-$HOME/tx}"
MANIFEST=""
R2_REMOTE="${PACKS_R2_REMOTE:-cf-r2:fhir-packs}"
RCLONE_CONFIG="${PACKS_RCLONE_CONFIG:-$HOME/.config/rclone/rclone.conf}"
PACK_BUILDER="${PACK_BUILDER_BIN:-pack-builder}"
PACKS_BASE_URL="${PACKS_BASE_URL:-https://packs.fhir.me}"
GH_REPO="${PACKS_GH_REPO:-jmandel/fhir-packs}"
DIRECT=0
DRY_RUN=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --base-dir) BASE_DIR="$2"; shift 2 ;;
    --manifest) MANIFEST="$2"; shift 2 ;;
    --r2-remote) R2_REMOTE="$2"; shift 2 ;;
    --rclone-config) RCLONE_CONFIG="$2"; shift 2 ;;
    --pack-builder) PACK_BUILDER="$2"; shift 2 ;;
    --direct) DIRECT=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "error: unknown option '$1'" >&2; exit 1 ;;
  esac
done

MANIFEST="${MANIFEST:-$BASE_DIR/manifest.json}"
if [[ ! -f "$MANIFEST" ]]; then
  echo "error: manifest not found at $MANIFEST" >&2
  exit 1
fi

command -v jq >/dev/null || { echo "error: jq required" >&2; exit 1; }
command -v rclone >/dev/null || { echo "error: rclone required" >&2; exit 1; }
command -v "$PACK_BUILDER" >/dev/null || { echo "error: pack-builder binary not found ($PACK_BUILDER)" >&2; exit 1; }

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/tx-r2-sync.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

RUN_ID="$(date -u +%Y%m%dT%H%M%SZ)-$$"
STAGE_META="$WORK_DIR/meta"
mkdir -p "$STAGE_META/descriptors" "$STAGE_META/merkle"

# Fetch currently published edition fileSha set from packs.fhir.me registry snapshot
EXISTING_SHAS="$WORK_DIR/existing_shas.txt"
: > "$EXISTING_SHAS"
if HEAD_JSON="$(curl -fsSL "$PACKS_BASE_URL/releases/v1/registry.json" 2>/dev/null)"; then
  SNAP_SHA="$(printf '%s' "$HEAD_JSON" | jq -r '.payloadB64' | base64 -d 2>/dev/null | jq -r '.snapshotSha // empty' || true)"
  if [[ -n "$SNAP_SHA" ]]; then
    curl -fsSL "$PACKS_BASE_URL/registry/${SNAP_SHA}.json" 2>/dev/null \
      | jq -r '.editions[]?.fileSha // empty' | sort -u > "$EXISTING_SHAS" || true
  fi
fi

# Collect unique editions from manifest.json
EDITIONS_JSON="$WORK_DIR/editions.json"
jq -c '[.editions[]? | select(.path != null)]' "$MANIFEST" > "$EDITIONS_JSON"
TOTAL="$(jq 'length' "$EDITIONS_JSON")"
UPLOADED=0
INVENTORY_ITEMS=()

echo "[tx-r2-sync] inspecting $TOTAL editions from $MANIFEST (published=$(wc -l < "$EXISTING_SHAS"))"

for idx in $(seq 0 $((TOTAL - 1))); do
  REL_PATH="$(jq -r ".[$idx].path" "$EDITIONS_JSON")"
  DECLARED_SHA="$(jq -r ".[$idx].sha256 // empty" "$EDITIONS_JSON")"
  ED_NAME="$(jq -r ".[$idx].name // empty" "$EDITIONS_JSON")"
  ED_ID="$(jq -r ".[$idx].id // empty" "$EDITIONS_JSON")"
  ABS_PATH="$BASE_DIR/$REL_PATH"

  if [[ ! -f "$ABS_PATH" ]]; then
    echo "[tx-r2-sync] WARN: missing edition file $ABS_PATH (skipping)" >&2
    continue
  fi

  ACTUAL_SHA="$(sha256sum "$ABS_PATH" | awk '{print $1}')"
  if [[ -n "$DECLARED_SHA" && "$ACTUAL_SHA" != "$DECLARED_SHA" ]]; then
    echo "[tx-r2-sync] ERROR: sha256 mismatch for $REL_PATH (manifest=$DECLARED_SHA actual=$ACTUAL_SHA)" >&2
    exit 1
  fi

  if grep -qx "$ACTUAL_SHA" "$EXISTING_SHAS"; then
    echo "[tx-r2-sync] up-to-date: $REL_PATH ($ACTUAL_SHA)"
    continue
  fi

  echo "[tx-r2-sync] NEW/CHANGED edition: $REL_PATH ($ACTUAL_SHA)"
  if [[ "$DRY_RUN" -eq 1 ]]; then
    UPLOADED=$((UPLOADED + 1))
    continue
  fi

  # Compute BLAKE3 Merkle tree + descriptor metadata WITHOUT copying the large .db locally!
  LEAF_ARGS=(
    leaf
    --edition "$ABS_PATH"
    --cas "$STAGE_META"
    --descriptors-dir "$STAGE_META/descriptors"
    --merkle-dir "$STAGE_META/merkle"
    --merkle
  )
  if [[ "$DIRECT" -eq 1 && -n "${PACK_EDITION_SIGN_KEY_HEX:-}" ]]; then
    LEAF_ARGS+=(--key-env PACK_EDITION_SIGN_KEY_HEX)
  fi
  REPORT_JSON="$("$PACK_BUILDER" "${LEAF_ARGS[@]}")"
  DESC_SHA="$(printf '%s' "$REPORT_JSON" | jq -r '.descriptorSha')"
  CHUNK_BYTES="$(printf '%s' "$REPORT_JSON" | jq -r '.chunkBytes // 32768')"
  PREFIX="${ACTUAL_SHA:0:2}"

  if [[ "$DIRECT" -eq 1 ]]; then
    # Stream original unmodified .db directly to immutable CAS (zero extra VM copy)
    rclone --config "$RCLONE_CONFIG" copyto "$ABS_PATH" \
      "$R2_REMOTE/cas/sha256/$PREFIX/$ACTUAL_SHA" \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/octet-stream" \
      --s3-no-check-bucket
    for ext in "$CHUNK_BYTES.b3tree" "$CHUNK_BYTES.b3top" "b3tree" "b3top"; do
      if [[ -f "$STAGE_META/merkle/$ACTUAL_SHA.$ext" ]]; then
        rclone --config "$RCLONE_CONFIG" copyto "$STAGE_META/merkle/$ACTUAL_SHA.$ext" \
          "$R2_REMOTE/merkle/$ACTUAL_SHA.$ext" \
          --header-upload "Cache-Control: public, max-age=31536000, immutable" \
          --header-upload "Content-Type: application/octet-stream" \
          --s3-no-check-bucket
      fi
    done
    rclone --config "$RCLONE_CONFIG" copyto "$STAGE_META/descriptors/$DESC_SHA.json" \
      "$R2_REMOTE/descriptors/$DESC_SHA.json" \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/json" \
      --s3-no-check-bucket
    rclone --config "$RCLONE_CONFIG" copyto "$STAGE_META/descriptors/$DESC_SHA.json.sig" \
      "$R2_REMOTE/descriptors/$DESC_SHA.json.sig" \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/octet-stream" \
      --s3-no-check-bucket
  else
    # Least-privilege staging upload (no signing keys on tx.fhir.me host!)
    STAGE_PREFIX="$R2_REMOTE/staging/tx/$RUN_ID"
    rclone --config "$RCLONE_CONFIG" copyto "$ABS_PATH" \
      "$STAGE_PREFIX/cas/sha256/$PREFIX/$ACTUAL_SHA" \
      --header-upload "Content-Type: application/octet-stream" \
      --s3-no-check-bucket
    for ext in "$CHUNK_BYTES.b3tree" "$CHUNK_BYTES.b3top" "b3tree" "b3top"; do
      if [[ -f "$STAGE_META/merkle/$ACTUAL_SHA.$ext" ]]; then
        rclone --config "$RCLONE_CONFIG" copyto "$STAGE_META/merkle/$ACTUAL_SHA.$ext" \
          "$STAGE_PREFIX/merkle/$ACTUAL_SHA.$ext" \
          --header-upload "Content-Type: application/octet-stream" \
          --s3-no-check-bucket
      fi
    done
    rclone --config "$RCLONE_CONFIG" copyto "$STAGE_META/descriptors/$DESC_SHA.json" \
      "$STAGE_PREFIX/descriptors/$DESC_SHA.json" \
      --header-upload "Content-Type: application/json" \
      --s3-no-check-bucket
  fi

  HOT_FILE="$ACTUAL_SHA.$CHUNK_BYTES.pack"
  if [[ -f "$STAGE_META/hot/$HOT_FILE" ]]; then
    HOT_DEST="$R2_REMOTE"
    if [[ "$DIRECT" -ne 1 ]]; then HOT_DEST="$STAGE_PREFIX"; fi
    rclone --config "$RCLONE_CONFIG" copyto "$STAGE_META/hot/$HOT_FILE" \
      "$HOT_DEST/hot/$HOT_FILE" --ignore-existing --s3-no-check-bucket \
      --header-upload "Cache-Control: public, max-age=31536000, immutable" \
      --header-upload "Content-Type: application/octet-stream"
  fi

  INVENTORY_ITEMS+=("$(jq -nc --arg path "$REL_PATH" --arg sha "$ACTUAL_SHA" --arg desc "$DESC_SHA" --arg name "$ED_NAME" --arg id "$ED_ID" '{path:$path,fileSha:$sha,descriptorSha:$desc,name:$name,id:$id}')")
  UPLOADED=$((UPLOADED + 1))
done

echo "[tx-r2-sync] completed: $UPLOADED new/changed editions"

if [[ "$DRY_RUN" -eq 0 && "$UPLOADED" -gt 0 && -n "${PACKS_GH_DISPATCH_TOKEN:-}" ]]; then
  INVENTORY_JSON="$(printf '%s\n' "${INVENTORY_ITEMS[@]}" | jq -s '.')"
  PAYLOAD="$(jq -nc --arg runId "$RUN_ID" --argjson direct "$( [[ "$DIRECT" -eq 1 ]] && echo true || echo false )" --argjson editions "$INVENTORY_JSON" \
    '{event_type:"tx-edition-updated",client_payload:{runId:$runId,direct:$direct,editions:$editions}}')"
  curl -fsSL -X POST \
    -H "Accept: application/vnd.github+json" \
    -H "Authorization: Bearer $PACKS_GH_DISPATCH_TOKEN" \
    -H "X-GitHub-Api-Version: 2022-11-28" \
    "https://api.github.com/repos/$GH_REPO/dispatches" \
    -d "$PAYLOAD"
  echo "[tx-r2-sync] dispatched tx-edition-updated ($RUN_ID) to $GH_REPO"
fi
