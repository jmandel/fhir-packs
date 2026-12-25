#!/usr/bin/env bash
# up.sh rs|js|jsc PORT OUTDIR -- start a server inside a systemd user scope limited to 4 CPUs (CPUQuota=400%, pinned
# to CPUS, default 0-3) and 16 GiB (MemoryMax, no swap); wait for /r4/metadata; write OUTDIR/unit, wrapper.pid, start.txt.
# DATA=hs: the Health Samurai benchmark data set (mkman-hs.py) instead.
# rs: $RS on mkman.py's manifest (KEEP_ALL: every edition but CPT); js: task160/js `node server.js`; jsc: `node cluster.js`.
set -uo pipefail
side=$1; port=$2; out=$3; cpus=${CPUS:-0-3}
H=~/hobby/.agent-scratch/fhirsmith-next; T=$H/task171
mkdir -p $out; export TMPDIR=$T/tmp
jsman=$out/manifest.json
if [ "${DATA:-}" = hs ]; then python3 $T/scripts/mkman-hs.py $out $port || exit 1; jsman=$out/manifest-js.json; export JS_PACKAGES=$out/packages.json
else KEEP_ALL=1 python3 $H/task150/scripts/mkman.py $out/manifest.json $port "" "${OV:-}"; fi
unit=lt171-$(basename $(dirname $out))-$$; echo $unit > $out/unit
W="systemd-run --user --scope --quiet --unit=$unit -p MemoryMax=${MEM:-16G} -p MemorySwapMax=0 -p CPUQuota=${QUOTA:-400%} taskset -c $cpus"
t0=$(date +%s.%N)
if [ $side = rs ]; then
  export FHIRSMITH_PACKAGE_STORE_DIR=${PSTORE:-$T/pstore}
  setsid $W $RS --manifest $out/manifest.json > $out/server.log 2>&1 < /dev/null &
else
  rm -rf $out/js; m=; [ $side = jsc ] && m=cluster
  JS_MODE=$m setsid $W python3 $T/scripts/js171.py $port $out/js $jsman $H/task160/js > $out/server.log 2>&1 < /dev/null &
fi
wp=$!; echo $wp > $out/wrapper.pid
for i in $(seq 1 ${WAIT:-3000}); do
  kill -0 $wp 2>/dev/null || { echo "server exited"; tail $out/server.log; exit 1; }
  curl -fsS --max-time 2 "http://127.0.0.1:$port/r4/metadata" -o /dev/null 2>/dev/null && break
  sleep .1
done
curl -fsS --max-time 5 "http://127.0.0.1:$port/r4/metadata" -o /dev/null || { echo "server not up"; exit 1; }
echo "$side start $(echo "$(date +%s.%N) - $t0" | bc) s unit $unit" | tee $out/start.txt
