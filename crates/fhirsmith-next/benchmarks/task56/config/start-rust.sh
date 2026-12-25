#!/bin/bash
# usage: start-rust.sh NAME PORT ORDER(on|off) REUSE(on|off)   (pinned to CPUs 0-2,6-8)
S=$HOME/hobby/.agent-scratch/fhirsmith-next/runs/task56
NAME=$1 PORT=$2 ORDER=$3 REUSE=$4 BIN=$S/server-main
RUN=$S/run-$NAME; mkdir -p $RUN; rm -f $RUN/session.sqlite*
if ss -ltn | awk '{print $4}' | grep -q ":$PORT\$"; then echo "port $PORT in use" >&2; exit 1; fi
python3 -I - "$RUN" "$PORT" "$S/manifest-shared.json" <<'PY'
import json, sys
run, port, src = sys.argv[1:4]
m = json.load(open(src))
m['listen'] = f'127.0.0.1:{port}'; m['session_db'] = f'{run}/session.sqlite'
json.dump(m, open(f'{run}/manifest.json', 'w'), indent=1)
PY
T0=$(date +%s.%N)
FHIRSMITH_EXPANSION_ORDER=$ORDER TMPDIR=$S/tmp setsid nohup taskset -c 0-2,6-8 $BIN --manifest $RUN/manifest.json --answer-reuse $REUSE > $RUN/server.log 2>&1 < /dev/null &
echo $! > $RUN/server.pid
for i in $(seq 1 1800); do
  if [ "$(curl -s -o /dev/null -w '%{http_code}' -m 3 http://127.0.0.1:$PORT/r4/metadata)" = 200 ]; then
    echo "$(date +%s.%N) - $T0" | bc > $RUN/startup-seconds
    echo "$NAME pid $(cat $RUN/server.pid) ready after $(cat $RUN/startup-seconds) s" >&2; echo "http://127.0.0.1:$PORT/r4"; exit 0; fi
  kill -0 $(cat $RUN/server.pid) 2>/dev/null || { echo "$NAME exited" >&2; tail -5 $RUN/server.log >&2; exit 1; }
  sleep 0.1
done
echo "$NAME not ready" >&2; exit 1
