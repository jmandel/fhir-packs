#!/usr/bin/env bash
# down.sh OUTDIR -- stop the scope up.sh started, remove the JS data copy, cut big logs
out=$1; unit=$(cat $out/unit 2>/dev/null); wp=$(cat $out/wrapper.pid 2>/dev/null)
[ -n "$wp" ] && kill -TERM -- -$wp 2>/dev/null
[ -n "$unit" ] && systemctl --user stop $unit.scope 2>/dev/null
sleep 2; [ -n "$wp" ] && kill -KILL -- -$wp 2>/dev/null
rm -rf $out/js/terminology-cache
for f in $out/js/logs/*; do [ -f "$f" ] && tail -n 300 "$f" > "$f.tail" && rm "$f"; done
if [ -f $out/server.log ] && [ $(stat -c %s $out/server.log) -gt 5000000 ]; then { head -n 300 $out/server.log; echo "... (cut by down.sh)"; tail -n 300 $out/server.log; } > $out/server.log.cut && mv $out/server.log.cut $out/server.log; fi; true
