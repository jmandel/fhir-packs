#!/bin/bash
# pf.sh NAME BIN IDS -- pf.py on rs0 = BIN alone
K=~/hobby/.agent-scratch/fhirsmith-next/task180; T=$K/../task163; n=$1
b=$2; [[ $b = /* ]] || b=$K/bin/$b
FHIRSMITH_ANSWER_REUSE=off RS0=$b NORS1=1 SRV=rs0 SIDECAR=off NOJS=1 BT=${BT:-600} $T/scripts/trio.sh t180-$n python3 $K/scripts/pf.py $K/runs/$n $3 > $K/logs/$n.log 2>&1
rm -rf $T/runs/t180-$n; tail -3 $K/logs/$n.log
