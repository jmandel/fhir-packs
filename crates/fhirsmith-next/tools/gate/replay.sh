#!/usr/bin/env bash
# replay.sh SIDE NAME [BINARY] -- (takes the heavy lock unless GATE_LOCK_HELD=1 or an ancestor flock already holds it)
# fresh server (rs: BINARY on the replay manifest; js: JS_CHECKOUT via js405.py on the same manifest), replay the
# recorded corpus serially for PASSES (default p1) into $GATE_OUT/replay/NAME/PASS/candidate (single release) or
# $GATE_OUT/replay/NAME-REL/PASS/candidate (when RELS lists multiple releases, e.g. RELS="r4 r5", reusing ONE rs server
# for all releases). REL=r5 for a single /r5 run. A body cache-id parameter (withdrawn upstream) is moved to the
# X-Cache-Id header (replay.py --cache-id-header-only).
#
# Runs tools/replay_r4_report.py from WT (default: the checkout containing this script). The manifest is
# t1_manifest.py's replay manifest ($out/manifest.json; the editions used in $out/editions.json): the
# ${CONFIG_ROOT:-$WT}/config/replay.t1.local.json editions taken by file name from FHIRSMITH_EDITIONS, with the sha256
# of those files. Inputs outside the repository, each an overridable default:
#   GATE_SCRATCH   ~/hobby/.agent-scratch/fhirsmith-next;  GATE_OUT $GATE_SCRATCH/gate;  LOCK $GATE_SCRATCH/heavy.lock
#   and t1_manifest.py's: FHIRSMITH_EDITIONS, MANIFEST_BASE, SUPPLEMENTS, SHA_CACHE, CONFIG_ROOT
#   CORPUS_CALLS   ~/hobby/.agent-scratch/igcorpus/corpus/calls
#   CORPUS_BUILDS  ~/hobby/.agent-scratch/engine-pr-draft/replay/builds.txt
#   HARNESS        ~/hobby/fhirsmith-harness/replay
#   STORE          $GATE_OUT/pstore-gate (package store);  JS_CHECKOUT $GATE_SCRATCH/js-main (js side only)
# Other settings: PORT, WRAP, WAIT, PASSES, REL, RELS, GATE_LOCK_HELD.
set -euo pipefail
side=$1; name=$2; bin=${3:-}
read -r -a rels <<< "${RELS:-${REL:-r4}}"
if [ "${#rels[@]}" -eq 0 ]; then
  echo "replay.sh: no releases specified" >&2
  exit 2
fi
if [ "$side" != "rs" ] && [ "${#rels[@]}" -gt 1 ]; then
  echo "replay.sh: multi-release RELS='${rels[*]}' is only supported for side=rs" >&2
  exit 2
fi
first_rel=${rels[0]}

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WT=${WT:-$(cd "$HERE/../.." && pwd)}
H=${GATE_SCRATCH:-$HOME/hobby/.agent-scratch/fhirsmith-next}; T=${GATE_OUT:-$H/gate}; out=$T/replay/$name
lock_file=${LOCK:-$H/heavy.lock}

lock_held_by_ancestor() {
  local target p ppid fd
  target=$(readlink -f "$1" 2>/dev/null || echo "$1")
  p=$PPID
  while [ -n "$p" ] && [ "$p" -gt 1 ] 2>/dev/null; do
    if [ -r "/proc/$p/comm" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = "flock" ]; then
      for fd in /proc/"$p"/fd/*; do
        if [ "$(readlink -f "$fd" 2>/dev/null || true)" = "$target" ]; then
          return 0
        fi
      done
    fi
    ppid=$(awk '/^PPid:/ {print $2}' "/proc/$p/status" 2>/dev/null || true)
    [ -n "$ppid" ] && [ "$ppid" != "$p" ] || break
    p=$ppid
  done
  return 1
}

if [ "${GATE_LOCK_HELD:-0}" != 1 ] && ! lock_held_by_ancestor "$lock_file"; then
  exec 9>"$lock_file"; flock 9
fi

rm -rf "$out"; mkdir -p "$out/tmp"; export TMPDIR=$out/tmp
cd "$WT"
port=${PORT:-19845}; [ "$side" = js ] && port=${PORT:-19843}
python3 "$HERE/t1_manifest.py" "$out/manifest.json" "$port" "$out" replay > "$out/editions.json"
t0=$(date +%s.%N)
if [ "$side" = rs ]; then
  cp "$bin" "$out/server"; sha256sum "$out/server" > "$out/binary.sha256"
  export FHIRSMITH_PACKAGE_STORE_DIR=${STORE:-$T/pstore-gate}
  setsid timeout 7200 ${WRAP:-} "$out/server" --manifest "$out/manifest.json" > "$out/server.log" 2>&1 < /dev/null & srv=$!
else
  JS_RELEASE=$first_rel setsid timeout 7200 python3 "$HERE/js405.py" "$port" "$out/js" "$out/manifest.json" "${JS_CHECKOUT:-$H/js-main}" > "$out/server.log" 2>&1 < /dev/null & srv=$!
fi

cleanup() {
  if [ -n "${srv:-}" ]; then
    kill -TERM -- -"$srv" 2>/dev/null || true
    for _ in $(seq 1 60); do
      kill -0 "$srv" 2>/dev/null || break
      sleep 0.05
    done
    kill -KILL -- -"$srv" 2>/dev/null || true
  fi
  rm -rf "$out/js/terminology-cache"
}
trap cleanup EXIT

base=http://127.0.0.1:$port
ready=0
for _ in $(seq 1 3600); do
  kill -0 "$srv" 2>/dev/null || { tail "$out/server.log"; exit 1; }
  if curl -fsS --max-time 2 "$base/$first_rel/metadata" -o /dev/null 2>/dev/null; then
    ready=1
    break
  fi
  sleep .25
done
if [ "$ready" -ne 1 ]; then
  echo "replay.sh: server did not become ready on $base/$first_rel/metadata" >&2
  tail "$out/server.log" >&2 || true
  exit 1
fi
echo "start $(echo "$(date +%s.%N) - $t0" | bc) s" | tee "$out/start.txt"
[ -n "${WAIT:-}" ] && sleep "$WAIT"
t=${CORPUS_CALLS:-$HOME/hobby/.agent-scratch/igcorpus/corpus/calls}
b=${CORPUS_BUILDS:-$HOME/hobby/.agent-scratch/engine-pr-draft/replay/builds.txt}

multi_rel=0
[ "${#rels[@]}" -gt 1 ] && multi_rel=1

for rel in "${rels[@]}"; do
  if [ "$multi_rel" -eq 1 ]; then
    rel_out="$T/replay/$name-$rel"
    rm -rf "$rel_out"
    mkdir -p "$rel_out"
    for f in server.log manifest.json editions.json binary.sha256 start.txt; do
      [ -e "$out/$f" ] && ln -sfn "../$name/$f" "$rel_out/$f"
    done
  else
    rel_out="$out"
  fi
  for p in ${PASSES:-p1}; do
    mkdir -p "$rel_out/$p"
    timeout 1800 python3 tools/replay_r4_report.py capture "${HARNESS:-$HOME/hobby/fhirsmith-harness/replay}" candidate --format transcript --log "$t:$b" --target "$base" --fhir "$rel" --session client --pace serial --timeout 35 --cache-id-header-only --out "$rel_out/$p" > "$rel_out/$p/capture.log" 2>&1
    if [ "$multi_rel" -eq 1 ]; then
      echo "replay $rel $p $(tail -1 "$rel_out/$p/capture.log") $(grep -h elapsed_s "$rel_out/$p/candidate/meta.json")"
    else
      echo "$p $(tail -1 "$rel_out/$p/capture.log") $(grep -h elapsed_s "$rel_out/$p/candidate/meta.json")"
    fi
  done
done

pid=$(ss -ltnp "sport = :$port" | grep -o "pid=[0-9]*" | head -1 | cut -d= -f2 || true)
if [ -n "$pid" ] && [ -r "/proc/$pid/status" ]; then
  grep -E 'VmHWM|RssAnon' "/proc/$pid/status" | tr -s ' \n' ' ' > "$out/mem.txt" || true
  if [ "$multi_rel" -eq 1 ]; then
    for rel in "${rels[@]}"; do
      ln -sfn "../$name/mem.txt" "$T/replay/$name-$rel/mem.txt"
    done
  fi
fi
echo "replay2 $side $name done"
