#!/usr/bin/env bash
# Run outside the checkout with a fresh HOME, no inherited npm config or FHIR paths.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d /tmp/clean-cli-gate-XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
cd "$root/cli"
npm pack --dry-run --json --ignore-scripts >"$tmp/dry.json"
npm pack --json --ignore-scripts --pack-destination "$tmp" >"$tmp/pack.json"
cp "$root/scripts/verify-cli-tarball.mjs" "$tmp/check.mjs"
version=$(node -p 'require("./package.json").version')
cd "$tmp"
mkdir home
env -i HOME="$tmp/home" PATH="$(dirname "$(command -v node)"):$(dirname "$(command -v npm)"):/usr/bin:/bin" \
  node check.mjs "$version"
