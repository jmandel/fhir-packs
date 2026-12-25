#!/usr/bin/env bash
# usage: [WORKDIR=DIR] [FRESH=N] startrss.sh BIN OUT  (DIR holds work/ from gen.py)
# Resident memory and time to ready after start, three starts each: with the workload
# manifest (`with`; supplement indexes already built), without the 500k installed supplement
# (`without`), without any synthetic supplement (`none`); and N starts (default 0) with the
# workload manifest and an empty supplement index directory (`fresh`: every index is built).
H=${WORKDIR:-~/hobby/.agent-scratch/fhirsmith-next/task87}; B=$1; mkdir -p $2; O=$(cd $2 && pwd)
python3 - $H/work/manifest.json $O <<'PY'
import json,sys
m=json.load(open(sys.argv[1])); m['listen']='127.0.0.1:18798'
json.dump(m,open(sys.argv[2]+'/with.json','w'))
m['resources']=[r for r in m['resources'] if 'inst-500000' not in r]
json.dump(m,open(sys.argv[2]+'/without.json','w'))
m['resources']=[r for r in m['resources'] if 'task87-' not in r]
json.dump(m,open(sys.argv[2]+'/none.json','w'))
PY
start() { # manifest label
  $B --manifest $1 --answer-reuse off > $O/$2.log 2>&1 & pid=$!
  t0=$(date +%s.%N); until curl -fs -o /dev/null http://127.0.0.1:18798/r4/metadata; do sleep 0.05; done; t1=$(date +%s.%N)
  sleep 2; echo "$2 rss_mib=$(( $(grep VmRSS /proc/$pid/status | awk '{print $2}') / 1024 )) ready_s=$(echo "$t1 - $t0" | bc)"
  kill $pid; wait $pid 2>/dev/null
}
for i in $(seq ${FRESH:-0}); do
  python3 -c "import json,sys;m=json.load(open('$O/with.json'));m['supplement_index_dir']='$O/fresh-index-$i';json.dump(m,open('$O/fresh-$i.json','w'))"
  start $O/fresh-$i.json fresh-$i
done
for k in with without none; do
  for i in 1 2 3; do start $O/$k.json $k-$i; done
done
