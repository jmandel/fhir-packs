#!/bin/bash
# usage: stop.sh PIDFILE   stop the server a start script wrote PIDFILE for (SIGTERM, then SIGKILL after 15 s)
F=$1; [ -s "$F" ] || { echo "usage: $0 PIDFILE" >&2; exit 2; }
P=$(cat "$F")
if ! kill -0 "$P" 2>/dev/null; then echo "pid $P not running"; rm -f "$F"; exit 0; fi
case "$(tr '\0' ' ' < /proc/$P/cmdline)" in *server.js*) ;; *) echo "pid $P is not a FHIRsmith server.js process; not killing" >&2; exit 1;; esac
kill "$P"; for i in $(seq 1 30); do kill -0 "$P" 2>/dev/null || break; sleep 0.5; done
kill -0 "$P" 2>/dev/null && { kill -9 "$P"; sleep 0.5; }
rm -f "$F"; echo "stopped $P"
