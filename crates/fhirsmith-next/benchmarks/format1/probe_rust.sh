#!/bin/bash
# usage: probe_rust.sh WORK NAME BINARY MANIFEST [N]   (caller holds the heavy-run lock)
# Starts one Rust server as task 68 does (CPUs 0-2,6-8, --answer-reuse off, expansion order off), runs
# benchmarks/task68/probe.py with the server's CPU time (PROBE_PID) on CPUs 3-5,9-11, stops the server.
set -euo pipefail
W=$1; name=$2; bin=$3; manifest=$4; n=${5:-3000}; port=19891
here=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$W/probe-$name"; d=$W/probe-$name; rm -f "$d"/session.sqlite*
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
echo "load $(cut -d' ' -f1 /proc/loadavg)"
PROBE_PID=$pid timeout 900 taskset -c 3-5,9-11 python3 "$here/task68/probe.py" http://127.0.0.1:$port/r4 "$n"
