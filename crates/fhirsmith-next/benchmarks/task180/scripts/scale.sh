#!/usr/bin/env bash
# scale.sh SIDE TAG -- under the heavy lock: start SIDE (rs|js|jsc) in its 4 CPU / 16 GiB scope, check every mix request
# once (check.py), then for each mix (MIXES) and client count (LEVELS) run lg (pinned to LGCPUS) closed-loop for DUR s
# after 2 s warm-up. Results: task171/runs/TAG/MIX-cN/{summary.json,cg.json}; cg.json = cgroup before/after the run.
set -uo pipefail
side=$1; tag=$2
H=~/hobby/.agent-scratch/fhirsmith-next; T=$H/task171; D=$H/task150/data; R=$T/runs/$tag; port=${PORT:-19511}
LEVELS=${LEVELS:-"1 4 16 64 256"}; MIXES=${MIXES:-"cheap expand replay"}; DUR=${DUR:-20}; LGCPUS=${LGCPUS:-4,5,10,11}
exec 9>$H/heavy.lock; flock 9
rm -rf $R; mkdir -p $R
trap '$T/scripts/down.sh $R/srv' EXIT
$T/scripts/up.sh $side $port $R/srv || exit 1
unit=$(cat $R/srv/unit); cg() { python3 $T/scripts/cg.py $unit; }
sleep ${SETTLE:-10}; cg > $R/cg-idle.json; cat $R/cg-idle.json >> $R/progress.log
for mix in cheap expand; do python3 $H/task150/scripts/check.py $port $D/$mix.ndjson $R/check-$mix.ndjson 1; done
cg > $R/cg-checked.json
for mix in $MIXES; do
  f=$D/$mix.ndjson; order=random; [ $mix = replay ] && { f=$D/corpus-r4.ndjson; order=chain; }
  for c in $LEVELS; do
    d=$R/$mix-c$c; mkdir -p $d
    printf '{"base":"http://127.0.0.1:%s","duration_s":%s,"warmup_s":2,"groups":[{"name":"%s","file":"%s","clients":%s,"order":"%s","timeout_s":120}]}' $port $DUR $mix $f $c $order > $d/cfg.json
    echo "$(date +%T) $mix c$c" >> $R/progress.log
    a=$(cg); t0=$(date +%s.%N)
    GOMAXPROCS=4 taskset -c $LGCPUS $H/task150/bin/lg -config $d/cfg.json -out $d > $d/lg.out 2>&1
    b=$(cg); echo "{\"before\":$a,\"after\":$b,\"wall_s\":$(echo "$(date +%s.%N) - $t0" | bc)}" > $d/cg.json
    echo "$b" >> $R/progress.log; cut -c1-400 $d/lg.out >> $R/progress.log
    curl -fsS --max-time 30 -o /dev/null http://127.0.0.1:$port/r4/metadata || { echo "server gone after $mix c$c" >> $R/progress.log; cg >> $R/progress.log; exit 1; }
  done
done
cg > $R/cg-end.json; cat $(find /sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service -maxdepth 3 -name "$unit.scope" | head -1)/memory.stat > $R/memstat-end.txt 2>/dev/null; sleep 70; cg > $R/cg-idle70.json
echo done >> $R/progress.log
