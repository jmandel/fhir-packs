#!/bin/bash
# usage: run.sh WORK V5_BINARY T1_BINARY     (run the whole script under the heavy-run lock:
#   flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock benchmarks/format1/run.sh ...)
# Everything benchmarks/format1-performance.md reports, one server at a time.
set -euo pipefail
W=$(realpath -m "$1"); V5=$2; T1=$3
here=$(cd "$(dirname "$0")/.." && pwd); cd "$here/.."
T56=$HOME/hobby/.agent-scratch/fhirsmith-next/runs/task56
benchmarks/format1/setup.sh "$W" >/dev/null
export TMPDIR=$W/tmp JS_T1_WORK=$W; mkdir -p "$TMPDIR"
sha256sum "$V5" "$T1" > "$W/binaries.sha256"
uptime > "$W/load-start.txt"
# 1. task 56 driver over every case, both pools: v5 binary on v5 files, new binary on the same releases in
#    tx-terminology/1, the JS redesign/405 engine on the tx-terminology/1 files
timeout 7200 python3 benchmarks/task68/matrix.py "$W/matrix" "$W/results" \
  LK01,LK02,LK03,LK04,LK05,VC01,VC02,VC03,SS01,CM01,CM02,FS01,EX01,EX02,EX03,EX04,EX05,EX06,EX07,EX08 \
  "rust:t1:$T1:manifest=$W/manifest-shared-t1.json" "rust:v5:$V5" js-sqlite-v2-t1 2>&1 | tee "$W/matrix.log"
# 2. task 68 section 1: client time and server CPU per request kind
benchmarks/format1/probe_rust.sh "$W" v5 "$V5" "$T56/manifest-shared.json" > "$W/probe-v5.txt" 2>&1
benchmarks/format1/probe_rust.sh "$W" t1 "$T1" "$W/manifest-shared-t1.json" > "$W/probe-t1.txt" 2>&1
# 3. EX04 at 50 clients, both pools
# k6 v1.6.1 (release checksum checked); run_matrix.py's copy under runs/healthsamurai is gone
export K6=${K6:-$HOME/hobby/.agent-scratch/fhirsmith-next/task85/dl-k6/k6-v1.6.1-linux-amd64/k6}
timeout 1800 python3 benchmarks/format1/ex04_k6.py "$W/ex04" "v5=$V5:$W/manifest-ex04-v5.json" \
  "t1=$T1:$W/manifest-ex04-t1.json" 2>&1 | tee "$W/ex04.log"
uptime > "$W/load-end.txt"
echo "format1 performance run complete: $W"
