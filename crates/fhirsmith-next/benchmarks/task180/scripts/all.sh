#!/usr/bin/env bash
# all.sh -- task 180's load runs (main and the candidate alternated), then the 819-request run of the candidate.
set -uo pipefail
H=~/hobby/.agent-scratch/fhirsmith-next; K=$H/task180; L=$K/logs; S=$K/scripts
B0=$K/bin/server-main; B1=$K/bin/cand
sc() { echo "$(date +%T) scale $1 $2 ${MEM:-16G}"; RS=$2 LEVELS="$3" timeout 2400 $S/scale.sh rs t180-scale-$1 > $L/scale-$1.log 2>&1; echo "exit $?"; }
hs() { echo "$(date +%T) hs $1 $2"; RS=$2 TESTS="FS01 EX04 EX08" timeout 3000 $S/hs.sh rs t180-hs-$1 > $L/hs-$1.log 2>&1; echo "exit $?"; }
mm() { echo "$(date +%T) mm $1 $2"; FHIRSMITH_ANSWER_REUSE=off RS0=$2 NORS1=1 NOJS=1 BT=600 $H/task163/scripts/trio.sh t180-mm-$1 bash $S/mm.sh > $L/mm-$1.log 2>&1; echo "exit $?"; }
hs main1 $B0; hs cand1 $B1
mm main1 $B0; mm cand1 $B1
sc cand2 $B1 "16 64"; sc main2 $B0 "16 64"
MEM=1G MIXES="cheap expand" sc cand1g $B1 "64"; MEM=1G MIXES="cheap expand" sc main1g $B0 "64"
hs cand2 $B1; hs main2 $B0
mm cand2 $B1; mm main2 $B0
echo "$(date +%T) runA c180"
cd $H/task163 && FHIRSMITH_ANSWER_REUSE=off RS0=$B1 NORS1=1 timeout 9000 scripts/runA.sh c180 > logs/c180-runA.out 2>&1; echo "exit $?"
echo "$(date +%T) all done"
