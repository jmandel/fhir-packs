#!/bin/bash
# probe.sh NAME RS0 RS1 [IDS] -- probe.py in one trio.sh session (NOJS, reuse off). RS0/RS1: binaries or
# wrappers in task180/bin (wrap.sh makes one with a _RJEM_MALLOC_CONF). RS1=- : rs0 alone.
K=~/hobby/.agent-scratch/fhirsmith-next/task180; T=$K/../task163; n=$1
b0=$2; [[ $b0 = /* ]] || b0=$K/bin/$b0; b1=$3; [[ $b1 = /* ]] || b1=$K/bin/$b1
if [ "$3" = - ]; then x="NORS1=1"; else x="RS1=$b1"; fi
env FHIRSMITH_ANSWER_REUSE=off RS0=$b0 $x SIDECAR=off NOJS=1 BT=${BT:-900} $T/scripts/trio.sh t180-$n python3 $K/scripts/probe.py $K/results/$n.ndjson $4 > $K/logs/$n.log 2>&1
rm -rf $T/runs/t180-$n; grep -E "warmup|stopped|Error|exit" $K/logs/$n.log
