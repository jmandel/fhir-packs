#!/bin/bash
# mm.sh -- inside trio.sh (rs0 only): task 157's plateau as task172/scripts/mm.sh, then RSS / anon / LazyFree after 10 s and 60 s idle
T=~/hobby/.agent-scratch/fhirsmith-next/task157
kv=${SRVS#rs0=}; export RS=${kv%%:*} RSPID=${kv##*:}
m() { echo "rss $(awk '/^VmRSS/{print int($2/1024)}' /proc/$RSPID/status) anon $(awk '/^RssAnon/{print int($2/1024)}' /proc/$RSPID/status) lazyfree $(awk '/^LazyFree/{print int($2/1024)}' /proc/$RSPID/smaps_rollup) MiB"; }
python3 $T/bin/mem.py $RUN/mem.ndjson upload/cs300000-vc-first:16 upload/cs100000-vv-whole-first:4 vc/cc-mixed-1000:4 | grep -E 'start| 15 |idle'
echo "after load $(m)"; sleep 10; echo "after 10 s idle $(m)"; sleep 50; echo "after 60 s idle $(m)"; sleep 15; echo "after 75 s idle $(m)"
