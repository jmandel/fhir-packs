#!/usr/bin/env bash
# load.sh -- task 179: the task 171 load scenarios on main's binary (Rust), plus JS single scaling as a drift check.
set -uo pipefail
H=~/hobby/.agent-scratch/fhirsmith-next; T=$H/task171; L=$H/task179/logs
export RS=${RS:-$H/task147/server-c178}  # main 09e43a7 (the run used a copy of it)
echo "$(date +%T) scale rs"; timeout 1500 $T/scripts/scale.sh rs scale-rs-c179 > $L/scale-rs.log 2>&1; echo "exit $?"
echo "$(date +%T) scale js"; timeout 1500 $T/scripts/scale.sh js scale-js-c179 > $L/scale-js.log 2>&1; echo "exit $?"
echo "$(date +%T) hs rs"; timeout 3600 $T/scripts/hs.sh rs hs-rs-c179 > $L/hs-rs.log 2>&1; echo "exit $?"
echo "$(date +%T) restart rs"; timeout 600 flock $H/heavy.lock $H/task179/restart-rs.sh > $L/restart-rs.log 2>&1; echo "exit $?"
echo "$(date +%T) all done"
