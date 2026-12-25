# sourced by the start scripts. Args: NAME CODE_DIR DATA_SRC LIBRARY EXTRA_TX_JSON PORT CPULIST [RUNDIR]
R=$HOME/hobby/.agent-scratch/fhirsmith-next/runs/task56
start_fhirsmith() {
  local NAME=$1 CODE=$2 DATASRC=$3 LIB=$4 EXTRA=$5 PORT=$6 CPUS=$7 RUN=${8:-$R/run-$1}
  [ -n "$PORT" ] && [ -n "$CPUS" ] || { echo "usage: $0 PORT CPULIST [RUNDIR]" >&2; return 2; }
  export PATH=$HOME/.nvm/versions/node/v24.16.0/bin:$PATH
  if ss -ltn | awk '{print $4}' | grep -q ":$PORT\$"; then echo "port $PORT is in use" >&2; return 1; fi
  mkdir -p "$RUN/data" "$R/tmp"; RUN=$(cd "$RUN" && pwd)
  if [ -s "$RUN/server.pid" ] && kill -0 "$(cat "$RUN/server.pid")" 2>/dev/null; then echo "already running: pid $(cat "$RUN/server.pid") ($RUN/server.pid)" >&2; return 1; fi
  ln -sfn "$DATASRC/terminology-cache" "$RUN/data/terminology-cache"
  python3 -I - "$RUN/data/config.json" "$LIB" "$PORT" "$EXTRA" <<'PY'
import json, sys
out, lib, port, extra = sys.argv[1:5]
tx = {
    "enabled": True,
    "librarySource": lib,
    # as the upstream benchmark's servers/fhirsmith/config.json, except its internalLimit 10000 /
    # externalLimit 1000000: this code refuses to start with external > internal, so both are left
    # at the code defaults (externalLimit 10000, internalLimit 100000)
    "cacheTimeout": 30,
    "expansionCacheSize": 1000, "expansionCacheMemoryThreshold": 0,
    "endpoints": [{"path": "/r4", "fhirVersion": "4.0", "context": None}],
}
tx.update(json.loads(extra))
cfg = {"server": {"port": int(port)}, "stats": {"enabled": False}, "npmAudit": {"enabled": False}, "modules": {"tx": tx}}
json.dump(cfg, open(out, "w"), indent=1)
PY
  local LOG="$RUN/server.log" BASE="http://127.0.0.1:$PORT/r4" T0=$(date +%s.%N)
  ( cd "$CODE" && exec env FHIRSMITH_DATA_DIR="$RUN/data" TMPDIR="$R/tmp" NODE_ENV=production ${NODE_PATH_EXTRA:+NODE_PATH="$NODE_PATH_EXTRA"} \
      setsid nohup taskset -c "$CPUS" node --expose-gc server.js ) > "$LOG" 2>&1 < /dev/null &
  echo $! > "$RUN/server.pid"
  local PID=$(cat "$RUN/server.pid") i
  for i in $(seq 1 ${START_TIMEOUT:-600}); do
    if [ "$(curl -s -o /dev/null -w '%{http_code}' -m 5 "$BASE/metadata")" = 200 ]; then
      echo "$(echo "$(date +%s.%N) - $T0" | bc)" > "$RUN/startup-seconds"
      echo "$NAME pid $PID cpus $CPUS ready after $(cat "$RUN/startup-seconds") s; log $LOG; pid file $RUN/server.pid" >&2
      echo "$BASE"; return 0
    fi
    kill -0 "$PID" 2>/dev/null || { echo "$NAME exited during startup; see $LOG" >&2; tail -5 "$LOG" >&2; return 1; }
    sleep 1
  done
  echo "$NAME did not answer $BASE/metadata in ${START_TIMEOUT:-600} s (pid $PID still running); see $LOG" >&2; return 1
}
