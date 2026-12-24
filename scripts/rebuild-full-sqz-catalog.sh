#!/usr/bin/env bash
# Local only. Default is read-only planning. --build stages, signs, verifies, never publishes.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
cd "$(dirname "$0")/.."
root=${CATALOG_DIR:-$PWD/cli/.sqz-stage}
stage=${TX_STAGE:-/tmp/tx-ambient-stage}
manifest=$stage/tx-manifest.json
p=$root/private
bucket=${PACKS_R2_REMOTE:-cf-r2:fhir-packs}
export PACK_BUILDER_BIN=${PACK_BUILDER_BIN:-$PWD/crates/pack-builder/target/release/pack-builder}
r2(){ rclone --config "${PACKS_RCLONE_CONFIG:-$HOME/.config/cloudflare/rclone-r2.conf}" --s3-no-check-bucket "$@"; }
case ${1:---dry-run} in --build|--dry-run) ;; *) echo 'Expected --dry-run or --build' >&2; exit 2;; esac
mkdir -p "$p"
exec 9>"$p/build.lock"
flock -n 9
df -h /tmp "$root"
r2 copyto "$bucket/releases/v1/registry.json" "$p/live"
jq -er .payloadB64 "$p/live"|base64 -d >"$p/payload"
sha=$(jq -er .snapshotSha "$p/payload")
[[ $sha =~ ^[0-9a-f]{64}$ ]]
if [[ ! -f $p/snap ]]; then r2 copyto "$bucket/registry/$sha.json" "$p/snap"; fi
echo "$sha  $p/snap" | sha256sum -c -
jq -e '.editions|length==19' "$manifest" >/dev/null
jq -e --slurpfile tx "$manifest" '([.editions[].fileSha]|sort)==([$tx[0].editions[].sha256]|sort)' "$p/snap" >/dev/null
jq -er '.resources[]|select(type=="object" and (.space=="tx" or .space=="dicom" or .space=="ihe"))|.source|split("/")|last' "$manifest" >"$p/ambient"
while read -r name; do test -s "$stage/$name/package/package.json"; done <"$p/ambient"
[[ $(wc -l <"$p/ambient") == 3 && -d $stage/state ]]
r2 size "$bucket/samples" --json >"$p/samples.json"
jq -e '.count>=821' "$p/samples.json" >/dev/null
node scripts/sqz-catalog.mjs plan "$root" "$p/snap" "$manifest"
if [[ ${1:-} != --build ]]; then
  echo 'Planning only. No package builds, signing, publication or remote changes.'
  exit
fi
export TMPDIR=$p
# Retain a restartable source tree. Do not silently resume against changed inputs.
fingerprint=$(cat "$manifest" "$p/snap" "$PACK_BUILDER_BIN" | sha256sum)
if [[ -e $p/fingerprint ]]; then [[ $(cat "$p/fingerprint") == "$fingerprint" ]] || { echo 'Use a fresh CATALOG_DIR for changed inputs.' >&2; exit 1; }; fi
echo "$fingerprint" >"$p/fingerprint"
r2 copy "$bucket/samples" "$root/samples" --transfers 12
r2 check "$bucket/samples" "$root/samples"
node scripts/sqz-catalog.mjs build "$root" "$p/snap" "$manifest"
TX_LOCAL_STAGE=1 bash scripts/tx-r2-sync.sh "$root" "$stage"
wasm=${ENGINE_WASM:-/tmp/wave2-reg/candidate.wasm}
engine=$(sha256sum "$wasm"|cut -d' ' -f1)
mkdir -p "$root/engine/$engine" "$root/releases/v1"
cp "$wasm" "$root/engine/$engine/fhir-validator.wasm"
brotli -9 -fk "$root/engine/$engine/fhir-validator.wasm"
[[ -s $p/epoch ]] || date +%s >"$p/epoch"
now=$(cat "$p/epoch")
node --input-type=module -e 'import {DEFAULT_TRUST_STORE as t} from "./cli/src/trust.mjs"; console.log(JSON.stringify({...t,pinnedEngineSha:process.argv[1]}))' "$engine" >"$root/releases/v1/trust.json"
(
  source "${PACKS_SIGNING_ENV:-$HOME/.config/cloudflare/fhir-packs-hybrid-signing.env}"
  export PACK_REGISTRY_SIGN_KEY_HEX
  "$PACK_BUILDER_BIN" registry --catalog "$root" --tx-manifest "$manifest" --engine-sha "$engine" \
    --channel stable --sequence 1 --trust-epoch "${TRUST_EPOCH:-sqz-1}" --issued-at "$now" --expires-at "$((now+90*86400))" \
    --key-env PACK_REGISTRY_SIGN_KEY_HEX
)
node scripts/sqz-catalog.mjs verify "$root" "$p/snap" "$manifest"
"${PACK_VERIFY_BIN:-crates/pack-trust/target/debug/pack-verify}" --dir "$root" --trust-store "$root/releases/v1/trust.json"
du -sh "$root" "$root/sqz"
