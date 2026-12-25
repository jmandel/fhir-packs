#!/usr/bin/env bash
# usage: official.sh NAME PORT BINARY -- fresh server on the official manifest of t1_manifest.py (editions from
# FHIRSMITH_EDITIONS),
# then tools/ecosystem_official.py from WT (default: the checkout containing this script) for R4 and R5, into
# $GATE_OUT/official/NAME. Does not take the lock itself (gate.sh runs it under flock).
#
# Inputs outside the repository, each an overridable default:
#   VALIDATOR      (required) the HL7 validator_cli.jar
#   TESTS          ~/hobby/.agent-scratch/fhirsmith-next/runs/sync-aad63954/suite/tests (official suite tests dir: HL7/fhir-tx-ecosystem-ig 7c7c7fd9)
#   GATE_SCRATCH   ~/hobby/.agent-scratch/fhirsmith-next;  GATE_OUT $GATE_SCRATCH/gate
#   STORE          $GATE_OUT/pstore-gate (package store)
#   and t1_manifest.py's: FHIRSMITH_EDITIONS, CONFIG_ROOT, MANIFEST_BASE, SUPPLEMENTS, SHA_CACHE.
# Other settings: WRAPPER_ARGS, SUITES.
set -euo pipefail
name=$1; port=$2; bin=$3
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WT=${WT:-$(cd "$HERE/../.." && pwd)}; export CONFIG_ROOT=${CONFIG_ROOT:-$WT}
S=${GATE_SCRATCH:-$HOME/hobby/.agent-scratch/fhirsmith-next}
export GATE_OUT=${GATE_OUT:-$S/gate}
tests=${TESTS:-$S/runs/sync-aad63954/suite/tests}
d=$GATE_OUT/official/$name
rm -rf "$d"; mkdir -p "$d/tmp"
export TMPDIR="$d/tmp"
cp "$bin" "$d/server"
sha256sum "$d/server" > "$d/binary.sha256"
python3 $HERE/t1_manifest.py "$d/manifest.json" "$port" "$d" official > "$d/editions.json"
export FHIRSMITH_PACKAGE_STORE_DIR=${STORE:-$GATE_OUT/pstore-gate}
"$d/server" --manifest "$d/manifest.json" >"$d/server.log" 2>&1 &
pid=$!
pid_r4=""
pid_r5=""
trap 'kill $pid $pid_r4 $pid_r5 2>/dev/null || true; wait $pid $pid_r4 $pid_r5 2>/dev/null || true' EXIT
base=http://127.0.0.1:$port
ready=false
for i in $(seq 1 1200); do
 kill -0 "$pid"
 if curl -fsS --max-time 1 "$base/r4/metadata" >/dev/null 2>&1; then ready=true;break;fi
 sleep .25
done
$ready
cd "$WT"
for release in r4 r5; do
  timeout 2400 python3 tools/ecosystem_official.py --url "$base/$release" --validator ${VALIDATOR:?} ${WRAPPER_ARGS:-} ${SUITES:+--suites $SUITES} \
    --tests "$tests" --out "$d/official-$release" >"$d/official-$release.log" 2>&1 &
  eval "pid_$release=\$!"
done
fail=0
for release in r4 r5; do
  eval "rpid=\$pid_$release"
  if ! wait "$rpid"; then
    test -s "$d/official-$release/report.json" || fail=1
  fi
done
[ "$fail" -eq 0 ]
for release in r4 r5; do
  tail -1 "$d/official-$release.log"
done
grep -h "Package store" "$d/server.log"
echo "official done"
