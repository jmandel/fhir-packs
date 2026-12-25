#!/usr/bin/env bash
# restart.sh TAG -- under the heavy lock, on the Health Samurai data set in the 4 CPU / 16 GiB scope: Rust start with an
# empty package store, then again with the store it left; JS single process first start, then the same node command
# again on the data directory the first start left (its package value-set indexes built). Times to /r4/metadata.
set -uo pipefail
tag=$1; H=~/hobby/.agent-scratch/fhirsmith-next; T=$H/task171; R=$T/runs/$tag; port=19531
exec 9>$H/heavy.lock; flock 9
rm -rf $R; mkdir -p $R
for n in cold warm; do
  DATA=hs PSTORE=$R/pstore $T/scripts/up.sh rs $port $R/rs-$n > $R/rs-$n.txt 2>&1; echo "rs $n: $(tail -1 $R/rs-$n.txt)" >> $R/result.txt
  curl -s -o /dev/null -w "rs $n first expand %{time_total}s %{http_code}\n" "http://127.0.0.1:$port/r4/ValueSet/\$expand?url=http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113883.3.464.1003.103.12.1001&count=5" >> $R/result.txt
  $T/scripts/down.sh $R/rs-$n
done
du -sh $R/pstore >> $R/result.txt; rm -rf $R/pstore
DATA=hs WAIT=24000 $T/scripts/up.sh js $port $R/js > $R/js-first.txt 2>&1; echo "js first: $(tail -1 $R/js-first.txt)" >> $R/result.txt
wp=$(cat $R/js/wrapper.pid); np=$(pgrep -g $wp -x node | head -1)
[ -n "$np" ] || np=$(pgrep -s $wp -f 'server.js' | head -1)
mapfile -d '' -t E < /proc/$np/environ; cwd=$(readlink /proc/$np/cwd); mapfile -d '' -t C < /proc/$np/cmdline
kill -TERM -- -$wp; systemctl --user stop $(cat $R/js/unit).scope 2>/dev/null; sleep 5
du -shc $R/js/js/terminology-cache/*/.valuesets-2.db 2>/dev/null | tail -1 >> $R/result.txt
unit=lt171-$tag-re-$$; echo $unit > $R/js/unit; t0=$(date +%s.%N)
( cd $cwd && setsid systemd-run --user --scope --quiet --unit=$unit -p MemoryMax=16G -p MemorySwapMax=0 -p CPUQuota=400% taskset -c 0-3 env -i "${E[@]}" "${C[@]}" > $R/js/server-restart.log 2>&1 < /dev/null & echo $! > $R/js/wrapper.pid )
for i in $(seq 1 24000); do curl -fsS --max-time 2 "http://127.0.0.1:$port/r4/metadata" -o /dev/null 2>/dev/null && break; sleep .1; done
echo "js restart: $(echo "$(date +%s.%N) - $t0" | bc) s" >> $R/result.txt
grep -h "us.nlm.vsac\|us.cdc.phinvads\|Loading Time" $R/js/server-restart.log | cut -c1-120 >> $R/result.txt
$T/scripts/down.sh $R/js; echo done >> $R/result.txt
