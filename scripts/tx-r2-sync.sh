#!/usr/bin/env bash
# Stage the TX input tree and wrap changed databases. Never upload or sign here.
# From the TX host a resync hook can dispatch without holding registry or R2 credentials.
set -euo pipefail
if [[ ${1:-} == --dispatch ]]; then
  gh api "repos/${PACKS_GH_REPO:-jmandel/fhir-packs}/dispatches" -f event_type=tx-edition-updated
  exit
fi
catalog=${1:?usage: tx-r2-sync.sh CATALOG TX_STAGE [BASE_SNAPSHOT]}
stage=${2:?missing TX_STAGE}
base=${3:-}
builder=${PACK_BUILDER_BIN:-crates/pack-builder/target/release/pack-builder}
host=${TX_HOST:-fhirsmith-next.exe.xyz}
mkdir -p "$catalog/sqz" "$stage/state"
manifest="$stage/tx-manifest.json"
remote() { ssh -T -o BatchMode=yes -o StrictHostKeyChecking=yes "$host" "cd ~/tx && $1"; }
if [[ -z ${TX_LOCAL_STAGE:-} ]]; then
  remote 'cat manifest.json' >"$manifest.tmp"
  jq -e '.editions|length>0' "$manifest.tmp" >/dev/null
  mv "$manifest.tmp" "$manifest"
  jq -r '.resources[]|if type=="object" then select(.space=="tx" or .space=="dicom" or .space=="ihe")|.source else select(startswith("data/state/CodeSystem-")) end' "$manifest" >"$stage/files"
  while read -r src; do
    if [[ $src =~ ^mirror/packages/[a-zA-Z0-9._+-]+$ ]]; then
      remote "tar -C mirror/packages -cf - ${src##*/}/package" | tar -xf - -C "$stage" --no-same-owner
    elif [[ $src =~ ^data/state/CodeSystem-[a-zA-Z0-9._-]+\.json$ ]]; then
      remote "cat $src" >"$stage/state/${src##*/}"
    else exit 1; fi
  done <"$stage/files"
fi
jq -e '(.resources|length>0) and (.default_code_system_versions|length>0) and (.editions|length>0) and all(.editions[]; (.sha256|test("^[0-9a-f]{64}$")) and (.path|test("^(mirror|data)/editions/[a-zA-Z0-9._+-]+[.]db$")))' "$manifest" >/dev/null
tmp=$(mktemp -d "$catalog/.tx.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
while read -r sha src; do
  [[ $(df -Pk "$catalog" | awk 'END {print $4}') -gt 4194304 ]] || { echo "Insufficient TX staging space" >&2; exit 1; }
  if [[ -n $base ]] && jq -e --arg h "$sha" 'any(.editions[];.fileSha==$h)' "$base" >/dev/null; then continue; fi
  db=$tmp/edition.db
  if [[ -n ${TX_LOCAL_STAGE:-} ]]; then
    if [[ -f ${TX_CACHE:-/tmp/wave2-reg/raw}/$sha ]]; then db=${TX_CACHE:-/tmp/wave2-reg/raw}/$sha
    elif [[ -f "$catalog/source/$sha" ]]; then db="$catalog/source/$sha"
    else
      rclone --config "${PACKS_RCLONE_CONFIG:-$HOME/.config/cloudflare/rclone-r2.conf}" --s3-no-check-bucket copyto "${PACKS_R2_REMOTE:-cf-r2:fhir-packs}/cas/sha256/${sha:0:2}/$sha" "$db" || remote "cat $src" >"$db"
    fi
  else remote "cat $src" >"$db"; fi
  echo "$sha  $db" | sha256sum -c -
  marker="$catalog/.build/edition-$sha"
  if [[ -s "$marker" ]] && (cd "$catalog" && sha256sum -c ".build/edition-$sha"); then continue; fi
  "$builder" leaf --edition "$db" --cas "$catalog" --rights byo-restricted >"$tmp/leaf"
  jq -er --arg h "$sha" 'select(.fileSha==$h)|.sqz.sha256+"  sqz/"+.sqz.sha256+".sqz"' "$tmp/leaf" >"$marker"
  rm -f "$tmp/edition.db"
done < <(jq -r '.editions[]|.sha256+" "+.path' "$manifest")
