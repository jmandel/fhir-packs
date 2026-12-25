#!/bin/bash
# usage: profile_one.sh WORK NAME BINARY MANIFEST PATH [N]   (caller holds the heavy-run lock)
# Starts one Rust server (CPUs 0-2,6-8, --answer-reuse off), sends PATH (under /r4) N times on one kept-alive
# connection while `perf record -g` samples the server, then writes WORK/perf-NAME.txt (perf report, no children).
set -euo pipefail
W=$1; name=$2; bin=$3; manifest=$4; path=$5; n=${6:-20000}; port=19891
d=$W/profile-$name; mkdir -p "$d"; rm -f "$d"/session.sqlite*
python3 -I -c "import json,sys; m=json.load(open(sys.argv[1])); m['listen']='127.0.0.1:$port'; m['session_db']=sys.argv[2]; json.dump(m,open(sys.argv[3],'w'),indent=1)" \
  "$manifest" "$d/session.sqlite" "$d/manifest.json"
FHIRSMITH_EXPANSION_ORDER=off taskset -c 0-2,6-8 "$bin" --manifest "$d/manifest.json" --answer-reuse off >"$d/server.log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null || true; wait $pid 2>/dev/null || true' EXIT
for i in $(seq 1 720); do
  kill -0 $pid
  [ "$(curl -s -o /dev/null -w '%{http_code}' -m 2 http://127.0.0.1:$port/r4/metadata)" = 200 ] && break
  sleep .25
done
drive() { taskset -c 3-5,9-11 python3 -I -c "
import http.client,sys,time
c=http.client.HTTPConnection('127.0.0.1',$port,timeout=30); t=time.perf_counter()
for i in range(int(sys.argv[2])):
    c.request('GET','/r4'+sys.argv[1],headers={'Accept':'application/fhir+json'}); r=c.getresponse(); r.read(); assert r.status==200, r.status
print('%.4f ms/request' % ((time.perf_counter()-t)*1000/int(sys.argv[2])))" "$path" "$1"; }
drive 2000 >/dev/null
perf record -F 2999 ${PERF_CALLGRAPH:--g} -p $pid -o "$d/perf.data" -- sleep 600 >/dev/null 2>&1 &
rec=$!
sleep 1
drive "$n" > "$d/drive.txt"
kill -INT $rec; wait $rec || true
perf report -i "$d/perf.data" --no-children --percent-limit 0.7 --stdio 2>/dev/null | grep -v '^$' | head -150 > "$W/perf-$name.txt"
perf report -i "$d/perf.data" --no-children --sort dso,symbol --percent-limit 0.5 --stdio -g none 2>/dev/null | grep -v '^#' | grep -v '^$' | head -60 > "$W/perf-$name-flat.txt"
cat "$d/drive.txt"
