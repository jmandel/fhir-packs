#!/usr/bin/env bash
# gate.sh TAG -- fmt, clippy, tests, release build; the R4 and R5 replay corpus on a single fresh server compared with
# the JS oracle's capture (replay_cmp.py) and, for R4, with an earlier Rust build's capture (bodydiff.py); the official
# R4/R5 suites compared with a baseline run (official_diff.py). Each heavy step takes the lock; COLD=1 starts from an
# empty package store. See tools/gate/README.md.
#
# Locking: Do NOT wrap gate.sh in an outer `flock $LOCK`; gate.sh acquires $LOCK per heavy step internally. If an outer
# caller already holds $LOCK, set GATE_LOCK_HELD=1 (ancestor `flock` processes holding $LOCK are also auto-detected).
#
# Checkout: WT (default: the checkout containing this script). Outputs (logs, target dir, server copies, replay/ and
# official/ runs, package store): GATE_OUT. Inputs outside the repository, each an overridable default:
#   GATE_SCRATCH  ~/hobby/.agent-scratch/fhirsmith-next (base of the defaults below)
#   GATE_OUT      $GATE_SCRATCH/gate
#   LOCK          $GATE_SCRATCH/heavy.lock
#   FHIRSMITH_SSD_CAS   ~/hobby/.tx-cas (two-tier CAS SSD root)
#   FHIRSMITH_EDITIONS  $FHIRSMITH_SSD_CAS/gate-editions (edition files of the replay and official manifests;
#                 the tests read it too, its fixtures/ is their fixture edition dir)
#   JS_CAPTURE    $GATE_SCRATCH/runs/sync-aad63954/replay (jsnew-r4/p1, jsnew-r5/p1: the JS oracle's replay captures)
#   PREV_CAPTURE  $GATE_SCRATCH/runs/sync-aad63954/replay/gate-choices-r4/p1 (Rust R4 capture)
#   OFFICIAL_BASE $GATE_SCRATCH/runs/sync-aad63954/official/choices (Rust on suite 7c7c7fd9)
#   VALIDATOR     ~/hobby/.agent-scratch/main-official-1118/validator-7.0.6/validator_cli.jar
# and the inputs of replay.sh and official.sh (corpus, harness, manifest base, supplements, suite tests).
set -uo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export WT=${WT:-$(cd "$HERE/../.." && pwd)}
export GATE_SCRATCH=${GATE_SCRATCH:-$HOME/hobby/.agent-scratch/fhirsmith-next}; H=$GATE_SCRATCH
export GATE_OUT=${GATE_OUT:-$H/gate}; T=$GATE_OUT
export LOCK=${LOCK:-$H/heavy.lock}; L=$LOCK; tag=$1
cd "$WT"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$T/target} TMPDIR=$T/tmp
mkdir -p "$TMPDIR" "$T/logs"
export FHIRSMITH_SSD_CAS=${FHIRSMITH_SSD_CAS:-$HOME/hobby/.tx-cas}
export CONFIG_ROOT=$WT FHIRSMITH_EDITIONS=${FHIRSMITH_EDITIONS:-$FHIRSMITH_SSD_CAS/gate-editions}
export FHIRSMITH_EDITION_DIR=$FHIRSMITH_EDITIONS/fixtures  # the unit tests in src/ still read this name

lock_held_by_ancestor() {
  local target p ppid fd
  target=$(readlink -f "$1" 2>/dev/null || echo "$1")
  p=$PPID
  while [ -n "$p" ] && [ "$p" -gt 1 ] 2>/dev/null; do
    if [ -r "/proc/$p/comm" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = "flock" ]; then
      for fd in /proc/"$p"/fd/*; do
        if [ "$(readlink -f "$fd" 2>/dev/null || true)" = "$target" ]; then
          return 0
        fi
      done
    fi
    ppid=$(awk '/^PPid:/ {print $2}' "/proc/$p/status" 2>/dev/null || true)
    [ -n "$ppid" ] && [ "$ppid" != "$p" ] || break
    p=$ppid
  done
  return 1
}

if [ "${GATE_LOCK_HELD:-0}" != 1 ] && lock_held_by_ancestor "$L"; then
  echo "note: ancestor flock already holds $L; setting GATE_LOCK_HELD=1 to avoid deadlock" >&2
  export GATE_LOCK_HELD=1
fi

run_locked_timeout() {
  local secs=$1; shift
  if [ "${GATE_LOCK_HELD:-0}" = 1 ]; then
    timeout "$secs" "$@"
  else
    timeout "$secs" flock "$L" "$@"
  fi
}

fail_step() {
  local name=$1 rc=$2 log=$3
  echo "FAIL: $name exited $rc (see $log)" >&2
  [ -s "$log" ] && tail -20 "$log" >&2 || true
  exit "$rc"
}

gate_rc=0
echo "gate $tag on $(git rev-parse --short HEAD) $(date +%T)"

cargo fmt --check > "$T/logs/fmt-$tag.log" 2>&1; rc=$?
echo "fmt exit $rc"
[ "$rc" -eq 0 ] || fail_step "fmt" "$rc" "$T/logs/fmt-$tag.log"

run_locked_timeout 1800 cargo clippy --release --all-targets -- -D warnings > "$T/logs/clippy-$tag.log" 2>&1; rc=$?
echo "clippy exit $rc"
[ "$rc" -eq 0 ] || fail_step "clippy" "$rc" "$T/logs/clippy-$tag.log"

run_locked_timeout 3600 cargo test --release --locked --all-targets --no-fail-fast -- --include-ignored > "$T/logs/test-$tag.log" 2>&1; rc=$?
echo "test exit $rc"
grep -E "^test result" "$T/logs/test-$tag.log" | awk '{p+=$4; f+=$6} END {print "passed", p+0, "failed", f+0}' || true
if [ "$rc" -ne 0 ]; then
  grep -E "^test .* FAILED$" "$T/logs/test-$tag.log" | head -20 >&2 || true
  fail_step "cargo test" "$rc" "$T/logs/test-$tag.log"
fi

run_locked_timeout 1800 cargo build --release --locked > "$T/logs/build-$tag.log" 2>&1; rc=$?
echo "build exit $rc"
[ "$rc" -eq 0 ] || fail_step "cargo build" "$rc" "$T/logs/build-$tag.log"
cp "$CARGO_TARGET_DIR/release/fhirsmith-next" "$T/server-$tag" || fail_step "cp server" "$?" "$T/logs/build-$tag.log"
sha256sum "$T/server-$tag" || fail_step "sha256sum" "$?" "$T/logs/build-$tag.log"

[ "${COLD:-}" = 1 ] && rm -rf "$T/pstore-gate"

PORT=19886 RELS="r4 r5" timeout 3600 "$HERE/replay.sh" rs "gate-$tag" "$T/server-$tag" > "$T/logs/replay-$tag.log" 2>&1; rc=$?
grep -E '^(start |replay )' "$T/logs/replay-$tag.log" || true
[ "$rc" -eq 0 ] || fail_step "replay.sh" "$rc" "$T/logs/replay-$tag.log"
grep -h "Package store" "$T/replay/gate-$tag/server.log" || true

for rel in r4 r5; do
  python3 "$HERE/replay_cmp.py" "$T/replay/gate-$tag-$rel/p1" "${JS_CAPTURE:-$H/runs/sync-aad63954/replay}/jsnew-$rel/p1" --out "$T/logs/replay-cmp-$tag-$rel.json" > "$T/logs/replay-cmp-$tag-$rel.txt" 2>&1; rc=$?
  head -8 "$T/logs/replay-cmp-$tag-$rel.txt" || true
  if [ "$rc" -ne 0 ]; then
    echo "FAIL: replay_cmp.py ($rel) exited $rc (see $T/logs/replay-cmp-$tag-$rel.txt)" >&2
    tail -20 "$T/logs/replay-cmp-$tag-$rel.txt" >&2 || true
    gate_rc=1
  fi
done

mkdir -p "$T/replay/task147-$tag" && ln -sfn "$T/replay/gate-$tag-r4/p1/candidate" "$T/replay/task147-$tag/candidate"
python3 "$HERE/bodydiff.py" "${PREV_CAPTURE:-$H/runs/sync-aad63954/replay/gate-choices-r4/p1}" "$T/replay/task147-$tag" > "$T/logs/bodydiff-$tag.txt" 2>&1; rc=$?
head -3 "$T/logs/bodydiff-$tag.txt" || true
if [ "$rc" -ne 0 ]; then
  echo "FAIL: bodydiff.py exited $rc (see $T/logs/bodydiff-$tag.txt)" >&2
  tail -20 "$T/logs/bodydiff-$tag.txt" >&2 || true
  gate_rc=1
fi

[ "${COLD:-}" = 1 ] && rm -rf "$T/pstore-gate"
VALIDATOR=${VALIDATOR:-$HOME/hobby/.agent-scratch/main-official-1118/validator-7.0.6/validator_cli.jar} WRAPPER_ARGS=--tight run_locked_timeout 5400 "$HERE/official.sh" "$tag" 19997 "$T/server-$tag" > "$T/logs/official-$tag.log" 2>&1; rc=$?
tail -3 "$T/logs/official-$tag.log" || true
grep -h "Package store" "$T/official/$tag/server.log" 2>/dev/null || true
[ "$rc" -eq 0 ] || fail_step "official.sh" "$rc" "$T/logs/official-$tag.log"

python3 "$HERE/official_diff.py" "${OFFICIAL_BASE:-$H/runs/sync-aad63954/official/choices}" "$T/official/$tag" > "$T/logs/official-diff-$tag.txt" 2>&1; rc=$?
cat "$T/logs/official-diff-$tag.txt" || true
if [ "$rc" -ne 0 ]; then
  echo "FAIL: official_diff.py exited $rc (see $T/logs/official-diff-$tag.txt)" >&2
  gate_rc=1
fi

echo "gate done $(date +%T) (exit $gate_rc)"
exit "$gate_rc"
