#!/usr/bin/env bash
# restart-rs.sh -- the Rust half of task171/scripts/restart.sh (caller holds the heavy lock): start on the Health
# Samurai data with an empty package store, then with the store it left.
set -uo pipefail
H=~/hobby/.agent-scratch/fhirsmith-next; T=$H/task171; R=$T/runs/restart-c179; port=19531
rm -rf $R; mkdir -p $R
for n in cold warm; do
  DATA=hs PSTORE=$R/pstore $T/scripts/up.sh rs $port $R/rs-$n > $R/rs-$n.txt 2>&1; echo "rs $n: $(tail -1 $R/rs-$n.txt)" >> $R/result.txt
  curl -s -o /dev/null -w "rs $n first expand %{time_total}s %{http_code}\n" "http://127.0.0.1:$port/r4/ValueSet/\$expand?url=http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113883.3.464.1003.103.12.1001&count=5" >> $R/result.txt
  $T/scripts/down.sh $R/rs-$n
done
du -sh $R/pstore >> $R/result.txt; rm -rf $R/pstore; cat $R/result.txt
