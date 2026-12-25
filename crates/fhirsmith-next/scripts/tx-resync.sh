#!/usr/bin/env bash
# Zero-downtime live resync for fhirsmith-next (Atom syndication and/or NLM VSAC).
#
# Runs completely out-of-band while fhirsmith-next keeps serving traffic, then
# pre-builds any missing package-store files, atomically replaces manifest.json,
# and triggers a zero-downtime SIGHUP hot-reload (via `systemctl reload` or `kill -HUP`).
#
# Usage:
#   tx-resync.sh [--atom] [--vsac] [OPTIONS]
#
# Modes:
#   --atom                 Sync binary editions + FHIR packages from Atom syndication feeds
#   --vsac                 Refresh local VSAC snapshot via tools/vsac_snapshot.py (requires VSAC_API_KEY)
#   (If neither --atom nor --vsac is passed, runs --atom, plus --vsac when VSAC_API_KEY is set.)
#
# Options:
#   --base-dir DIR         Deployment root containing manifest.json, bin/, data/, mirror/ (default: ~/tx)
#   --feed URL             R4 syndication feed URL (default: https://tx.fhir.org/r4/syndication)
#   --r5-feed URL          R5 syndication feed URL (default: https://tx.fhir.org/r5/syndication)
#   --env-file PATH        Optional env file with VSAC_API_KEY=... (default: <base-dir>/resync.env if present)
#   --service NAME         systemd service to reload (default: fhirsmith-next.service)
#   --pid-file PATH        Send SIGHUP to PID in file instead of systemd reload
#   --no-reload            Stage & swap manifest.json without sending reload signal
#   --force-reload         Trigger reload even if manifest and VSAC snapshot did not change
#   --keep-sources         Do not pass --delete-sources to tx-import sync
#   --no-upstream-order    Do not pass --upstream-order to tx-import sync
#   --strict-vsac          Do not pass --allow-failures to tools/vsac_snapshot.py
#   -h, --help             Show this help

set -euo pipefail

BASE_DIR="${TX_BASE_DIR:-$HOME/tx}"
FEED="https://tx.fhir.org/r4/syndication"
R5_FEED="https://tx.fhir.org/r5/syndication"
ENV_FILE=""
SERVICE="fhirsmith-next.service"
PID_FILE=""
DO_ATOM=0
DO_VSAC=0
EXPLICIT_MODE=0
DO_RELOAD=1
FORCE_RELOAD=0
DELETE_SOURCES=1
UPSTREAM_ORDER=1
VSAC_ALLOW_FAILURES=1

usage() {
  sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//'
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --atom) DO_ATOM=1; EXPLICIT_MODE=1; shift ;;
    --vsac) DO_VSAC=1; EXPLICIT_MODE=1; shift ;;
    --base-dir) BASE_DIR="$2"; shift 2 ;;
    --feed) FEED="$2"; shift 2 ;;
    --r5-feed) R5_FEED="$2"; shift 2 ;;
    --env-file) ENV_FILE="$2"; shift 2 ;;
    --service) SERVICE="$2"; shift 2 ;;
    --pid-file) PID_FILE="$2"; shift 2 ;;
    --no-reload) DO_RELOAD=0; shift ;;
    --force-reload) FORCE_RELOAD=1; shift ;;
    --keep-sources) DELETE_SOURCES=0; shift ;;
    --no-upstream-order) UPSTREAM_ORDER=0; shift ;;
    --strict-vsac) VSAC_ALLOW_FAILURES=0; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "error: unknown option '$1'" >&2; usage >&2; exit 1 ;;
  esac
done

MANIFEST="$BASE_DIR/manifest.json"
MIRROR_DIR="$BASE_DIR/mirror"
VSAC_ROOT="$BASE_DIR/data/vsac"
TX_IMPORT="${TX_IMPORT_BIN:-$BASE_DIR/bin/tx-import}"
SERVER_BIN="${FHIRSMITH_NEXT_BIN:-$BASE_DIR/bin/fhirsmith-next}"
VSAC_SCRIPT="${VSAC_SNAPSHOT_SCRIPT:-$BASE_DIR/src/tools/vsac_snapshot.py}"
LOCK_FILE="$BASE_DIR/tx-resync.lock"

if [[ -z "$ENV_FILE" && -f "$BASE_DIR/resync.env" ]]; then
  ENV_FILE="$BASE_DIR/resync.env"
fi
if [[ -n "$ENV_FILE" && -f "$ENV_FILE" ]]; then
  set -a
  # shellcheck disable=SC1090
  source "$ENV_FILE"
  set +a
fi

if [[ "$EXPLICIT_MODE" -eq 0 ]]; then
  DO_ATOM=1
  if [[ -n "${VSAC_API_KEY:-}" ]]; then
    DO_VSAC=1
  fi
fi

mkdir -p "$BASE_DIR" "$MIRROR_DIR"
exec 9>"$LOCK_FILE"
if ! flock -n 9; then
  echo "[tx-resync] another resync is already running ($LOCK_FILE); exiting" >&2
  exit 0
fi

log() {
  printf '[tx-resync] %s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >&2
}

old_manifest_sha=""
if [[ -f "$MANIFEST" ]]; then
  old_manifest_sha="$(sha256sum "$MANIFEST" | awk '{print $1}')"
fi
old_vsac_target=""
if [[ -e "$VSAC_ROOT/latest" ]]; then
  old_vsac_target="$(readlink -f "$VSAC_ROOT/latest" || true)"
fi

changed=0

# 1. Atom syndication mirror
if [[ "$DO_ATOM" -eq 1 ]]; then
  if [[ ! -x "$TX_IMPORT" ]]; then
    echo "error: tx-import binary not found at $TX_IMPORT" >&2
    exit 1
  fi
  log "syncing Atom syndication feeds ($FEED, $R5_FEED) -> $MIRROR_DIR"
  sync_args=(
    sync
    --feed "$FEED"
    --r5-feed "$R5_FEED"
    --out "$MIRROR_DIR"
  )
  if [[ "$UPSTREAM_ORDER" -eq 1 ]]; then
    sync_args+=(--upstream-order)
  fi
  if [[ "$DELETE_SOURCES" -eq 1 ]]; then
    sync_args+=(--delete-sources)
  fi
  "$TX_IMPORT" "${sync_args[@]}" > "$MIRROR_DIR/sync-report.json.tmp"
  mv -f "$MIRROR_DIR/sync-report.json.tmp" "$MIRROR_DIR/sync-report.json"

  # Merge mirror manifest with local non-Atom assets (CPT, registries, state, VSAC, server settings)
  python3 - "$MANIFEST" "$MIRROR_DIR/manifest.json" "$BASE_DIR/manifest.new.json" "$UPSTREAM_ORDER" <<'PY'
import json, pathlib, sys

old_path, mir_path, out_path, up_order = sys.argv[1:5]
old = json.loads(pathlib.Path(old_path).read_text()) if pathlib.Path(old_path).is_file() else {}
mir = json.loads(pathlib.Path(mir_path).read_text())

def prefix_mirror(item):
    if isinstance(item, str):
        return "mirror/" + item
    out = dict(item)
    if "path" in out:
        out["path"] = "mirror/" + out["path"]
    if "source" in out:
        out["source"] = "mirror/" + out["source"]
    return out

def is_mirror_entry(item):
    if isinstance(item, str):
        return item.startswith("mirror/")
    return any(str(item.get(k, "")).startswith("mirror/") for k in ("path", "source"))

# Preserve any non-mirror editions (e.g. AMA-licensed CPT) from existing manifest
local_editions = [e for e in old.get("editions", []) if not is_mirror_entry(e)]
editions = [prefix_mirror(e) for e in mir.get("editions", [])] + local_editions

# Preserve any non-mirror resources (e.g. data/state/*, vsac_snapshot) from existing manifest
local_r4 = [r for r in old.get("resources", []) if not is_mirror_entry(r)]
local_r5 = [r for r in old.get("r5_resources", []) if not is_mirror_entry(r)]
r4_resources = [prefix_mirror(r) for r in mir.get("resources", [])] + local_r4
r5_resources = [prefix_mirror(r) for r in mir.get("r5_resources", [])] + (local_r5 or local_r4)

defaults = dict(mir.get("default_code_system_versions", {}))
for k, v in old.get("default_code_system_versions", {}).items():
    defaults.setdefault(k, v)

merged = dict(old)
merged["listen"] = old.get("listen", mir.get("listen", "127.0.0.1:8001"))
if "public_base_url" in old:
    merged["public_base_url"] = old["public_base_url"]
elif "public_base_url" in mir:
    merged["public_base_url"] = mir["public_base_url"]
merged["fhirsmith_expansion_order"] = (up_order == "1")
merged["editions"] = editions
merged["resources"] = r4_resources
merged["r5_resources"] = r5_resources
merged["default_code_system_versions"] = defaults

pathlib.Path(out_path).write_text(json.dumps(merged, indent=2) + "\n")
PY

  new_manifest_sha="$(sha256sum "$BASE_DIR/manifest.new.json" | awk '{print $1}')"
  if [[ "$new_manifest_sha" != "$old_manifest_sha" ]]; then
    log "Atom mirror produced updated manifest ($new_manifest_sha)"
    changed=1
  else
    log "Atom mirror unchanged"
    rm -f "$BASE_DIR/manifest.new.json"
  fi
fi

# 2. VSAC incremental snapshot refresh
if [[ "$DO_VSAC" -eq 1 ]]; then
  if [[ -z "${VSAC_API_KEY:-}" ]]; then
    echo "error: --vsac requires VSAC_API_KEY (export it or place in $BASE_DIR/resync.env)" >&2
    exit 1
  fi
  if [[ ! -f "$VSAC_SCRIPT" ]]; then
    echo "error: vsac_snapshot.py not found at $VSAC_SCRIPT" >&2
    exit 1
  fi
  log "refreshing VSAC snapshot under $VSAC_ROOT"
  vsac_args=(--root "$VSAC_ROOT")
  if [[ "$VSAC_ALLOW_FAILURES" -eq 1 ]]; then
    vsac_args+=(--allow-failures)
  fi
  if [[ -n "$ENV_FILE" && -f "$ENV_FILE" ]]; then
    vsac_args+=(--env-file "$ENV_FILE")
  fi
  python3 "$VSAC_SCRIPT" "${vsac_args[@]}" > "$BASE_DIR/vsac-sync-report.json.tmp"
  mv -f "$BASE_DIR/vsac-sync-report.json.tmp" "$BASE_DIR/vsac-sync-report.json"

  new_vsac_target=""
  if [[ -e "$VSAC_ROOT/latest" ]]; then
    new_vsac_target="$(readlink -f "$VSAC_ROOT/latest" || true)"
  fi
  if [[ "$new_vsac_target" != "$old_vsac_target" ]]; then
    log "VSAC snapshot updated: $old_vsac_target -> $new_vsac_target"
    changed=1
  else
    log "VSAC snapshot unchanged"
  fi
fi

# 3. Pre-build package store, atomically swap manifest.json, and trigger SIGHUP hot-reload
if [[ "$changed" -eq 1 || "$FORCE_RELOAD" -eq 1 ]]; then
  target_manifest="$MANIFEST"
  if [[ -f "$BASE_DIR/manifest.new.json" ]]; then
    target_manifest="$BASE_DIR/manifest.new.json"
  fi
  if [[ -x "$SERVER_BIN" ]]; then
    log "pre-building package store for $target_manifest"
    "$SERVER_BIN" --manifest "$target_manifest" --build-package-store
  fi
  if [[ -f "$BASE_DIR/manifest.new.json" ]]; then
    if [[ -f "$MANIFEST" ]]; then
      cp -f "$MANIFEST" "$MANIFEST.prev"
    fi
    mv -f "$BASE_DIR/manifest.new.json" "$MANIFEST"
    log "atomically updated $MANIFEST"
  fi
  if [[ "$DO_RELOAD" -eq 1 ]]; then
    if [[ -n "$PID_FILE" && -f "$PID_FILE" ]]; then
      pid="$(cat "$PID_FILE")"
      log "sending SIGHUP to PID $pid"
      kill -HUP "$pid"
    else
      log "reloading $SERVICE (SIGHUP)"
      if [[ "$(id -u)" -eq 0 ]]; then
        systemctl reload "$SERVICE"
      else
        sudo systemctl reload "$SERVICE"
      fi
    fi
  else
    touch "$BASE_DIR/.reload-needed"
  fi
  # Clean up obsolete mirror editions no longer referenced by manifest.json (after reload!)
  if [[ "$DO_ATOM" -eq 1 ]]; then
    python3 - "$MANIFEST" "$MIRROR_DIR/editions" <<'PY'
import json, pathlib, sys
manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
ed_dir = pathlib.Path(sys.argv[2])
if ed_dir.is_dir():
    referenced = set()
    for e in manifest.get("editions", []):
        p = e if isinstance(e, str) else e.get("path", "")
        if p.startswith("mirror/editions/"):
            referenced.add(pathlib.Path(p).name)
    for f in ed_dir.glob("*.db"):
        if f.name not in referenced:
            print(f"[tx-resync] pruning superseded edition {f.name}", file=sys.stderr)
            f.unlink(missing_ok=True)
PY
  fi
  log "live resync finished (reloaded)"
else
  log "nothing changed; server untouched"
fi
