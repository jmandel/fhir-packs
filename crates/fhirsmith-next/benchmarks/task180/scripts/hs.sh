#!/usr/bin/env bash
# hs.sh SIDE TAG -- under the heavy lock: start SIDE (rs|js|jsc) on the Health Samurai data set in its 4 CPU / 16 GiB
# scope, run the benchmark's unmodified preflight, its warm-up (10 VUs, 5 s), then each test that passed preflight at
# 1, 10 and 50 VUs for DUR (30s), 5 s apart, k6 pinned to LGCPUS. Results: task171/hs/results/TAG/SIDE/{preflight.json,
# benchmark/TEST_vusN.json}; cgroup before/after each cell in task171/runs/TAG/cg/TEST_vusN.json.
set -uo pipefail
side=$1; tag=$2
H=~/hobby/.agent-scratch/fhirsmith-next; T=$H/task171; R=$T/runs/$tag; port=${PORT:-19521}; B=http://127.0.0.1:$port/r4
K="taskset -c ${LGCPUS:-4,5,10,11} $T/k6dl/k6-v1.6.1-linux-amd64/k6"; export K6_NO_USAGE_REPORT=true TMPDIR=$T/tmp
exec 9>$H/heavy.lock; flock 9
rm -rf $R $T/hs/results/$tag; mkdir -p $R/cg $T/hs/results/$tag/$side/benchmark
trap '$T/scripts/down.sh $R/srv' EXIT
DATA=hs WAIT=${WAIT:-24000} $T/scripts/up.sh $side $port $R/srv || exit 1
unit=$(cat $R/srv/unit); cg() { python3 $T/scripts/cg.py $unit; }
sleep ${SETTLE:-10}; cg > $R/cg-idle.json
cd $T/hs
$K run --quiet -e BASE_URL=$B -e SERVER_NAME=$side -e RUN_ID=$tag preflight/run.js > $R/preflight.log 2>&1
python3 -c "
import json;p=json.load(open('results/$tag/$side/preflight.json'))['tests'];print(' '.join(k for k,v in p.items() if v['status']=='pass'))" > $R/passed.txt || exit 1
echo "preflight passed: $(wc -w < $R/passed.txt) of 20: $(cat $R/passed.txt)" | tee -a $R/progress.log
[ -n "${PREFLIGHT_ONLY:-}" ] && exit 0
$K run --quiet --vus 10 --duration 5s -e BASE_URL=$B k6/warmup.js > $R/warmup.log 2>&1
for t in ${TESTS:-$(cat $R/passed.txt)}; do
  for v in ${VUS:-1 10 50}; do
    a=$(cg); t0=$(date +%s.%N)
    $K run --quiet --vus $v --duration ${DUR:-30s} -e BASE_URL=$B -e SERVER_NAME=$side -e TEST_ID=$t -e VUS=$v -e RUN_ID=$tag k6/${t:0:2}/$t.js > $R/k6-$t-$v.log 2>&1
    b=$(cg); echo "{\"before\":$a,\"after\":$b,\"wall_s\":$(echo "$(date +%s.%N) - $t0" | bc)}" > $R/cg/${t}_vus$v.json
    echo "$(date +%T) $t vus$v $(python3 -c "
import json;d=json.load(open('results/$tag/$side/benchmark/${t}_vus$v.json'));print('p50 %.1f p95 %.1f rps %.0f err %.3f fail %s' % (d['duration']['p50'],d['duration']['p95'],d['throughput'],d['error_rate'],d['checks_fail']))" 2>&1 | tail -1) $b" >> $R/progress.log
    curl -fsS --max-time 30 -o /dev/null $B/metadata || { echo "server gone after $t vus$v" >> $R/progress.log; exit 1; }
    sleep 5
  done
done
cg > $R/cg-end.json; cat $(find /sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service -maxdepth 3 -name "$unit.scope" | head -1)/memory.stat > $R/memstat-end.txt 2>/dev/null; sleep 70; cg > $R/cg-idle70.json; echo done >> $R/progress.log
