#!/usr/bin/env bash
# Produce every measurement STATUS.md reports, from one server binary, into one run directory.
#   tools/run_status.sh <run-dir> <server-binary> [port]
# Steps: Publisher replay (R4, R5) of this server and of the current JS FHIRsmith on the same edition
# files, the labelled ledger against both JS and the recorded tx.fhir.org answers,
# full published tx-ecosystem suite (R4, R5) with validator 7.0.6 in tight mode (as the validator's server mode
# and FHIRsmith's CI compare; docs/history/OFFICIAL-SUITE-FAILURES.md, Task 73) and no fixture tolerances, and the JS
# JS compatibility of every edition file (tools/js_edition_compat.py, FORMAT-COMPAT.md).
# Each step has its own timeout. The run directory must not exist.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
d=$(realpath -m "$1"); binary=$(realpath "$2"); port=${3:-19986}
runs=$(cd .. && pwd)/.agent-scratch/fhirsmith-next/runs
transcripts=../.agent-scratch/igcorpus/corpus/calls
builds_r4=../.agent-scratch/engine-pr-draft/replay/builds.txt
builds_r5="$runs/correctness-handoff-verified/builds-r5.txt"
validator=../.agent-scratch/fhirsmith-next/validator/7.0.6/validator_cli.jar
mkdir "$d" "$d/tmp"
export TMPDIR="$d/tmp"
if ss -ltn | grep -q "127.0.0.1:$port "; then echo "port $port is in use" >&2; exit 2; fi
cp "$binary" "$d/server"
python3 - "$d" "$port" <<'PY'
from pathlib import Path
import hashlib, json, subprocess, sys
d = Path(sys.argv[1]); port = sys.argv[2]; here = Path('config').resolve()
m = json.loads((here / 'replay.t1.local.json').read_text())
def paths(obj):
    if isinstance(obj, str): return str(here / obj)
    return {k: paths(v) if k in ('path', 'source', 'receipt') else v for k, v in obj.items()}
for k in ['resources', 'r5_resources', 'editions']: m[k] = list(map(paths, m[k]))
for k in ['language_registry', 'media_type_registry', 'ucum_essence', 'ucum_common_enumeration']: m[k] = paths(m[k])
m['session_db'] = str(d / 'sessions.sqlite'); m['listen'] = f'127.0.0.1:{port}'
m['supplement_index_dir'] = str((here / m['supplement_index_dir']).resolve())
(d / 'manifest.json').write_text(json.dumps(m, indent=2))
git = lambda *a: subprocess.run(['git', *a], capture_output=True, text=True).stdout.strip()
(d / 'build.json').write_text(json.dumps({
    'binary_sha256': hashlib.sha256((d / 'server').read_bytes()).hexdigest(),
    'commit': git('rev-parse', 'HEAD'), 'branch': git('rev-parse', '--abbrev-ref', 'HEAD'),
    'src_tree': git('rev-parse', 'HEAD:src'),
    'src_matches_commit': subprocess.run(['git', 'diff', '--quiet', 'HEAD', '--', 'src', 'Cargo.toml', 'Cargo.lock']).returncode == 0,
    'manifest': 'config/replay.t1.local.json', 'run_dir': str(d),
}, indent=2) + '\n')
PY
"$d/server" --manifest "$d/manifest.json" >"$d/server.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT
base="http://127.0.0.1:$port"
ready=false
for i in {1..480}; do
  kill -0 "$pid"
  if curl -fsS --max-time 1 "$base/r5/metadata" >/dev/null 2>&1; then ready=true; break; fi
  sleep .25
done
[[ "$ready" == true ]] || { echo "server not ready in 120 s" >&2; exit 2; }
echo "server ready on $base"
for release in r4 r5; do
  out="$d/publisher-$release"; mkdir "$out" "$out/tmp"
  builds=$builds_r4; [[ "$release" == r5 ]] && builds=$builds_r5
  cp "$builds" "$out/builds.txt"
  TMPDIR="$out/tmp" timeout 600 python3 tools/replay_r4_report.py capture ../fhirsmith-harness/replay candidate \
    --format transcript --log "$transcripts:$out/builds.txt" --target "$base" --fhir "$release" \
    --session client --pace serial --timeout 35 --out "$out" >"$out/capture.log" 2>&1
  ln -s "$runs/perf-integrated-replay-$release/reference" "$out/reference"
  python3 tools/replay_r4_report.py compare "$out/candidate" "$transcripts" "$out/builds.txt" >"$out/report.json"
  echo "replay $release done"
done
# Oracle of record: current JS FHIRsmith configured from the same resolved manifest (one process per release).
for release in r4 r5; do
  out="$d/publisher-$release"
  timeout 1800 python3 tools/js_oracle.py "$release" --manifest "$d/manifest.json" --builds "$out/builds.txt" \
    --out "$d/js-$release" ${JS_CHECKOUT:+--js "$JS_CHECKOUT"}
  python3 tools/label_differences.py "$out/candidate" "$transcripts" "$out/builds.txt" \
    --js-run "$d/js-$release/candidate" --ledger "$out/labels.jsonl" >"$out/labels.txt"
  cat "$out/labels.txt"
done
for release in r4 r5; do
  timeout 2400 python3 tools/ecosystem_official.py --url "$base/$release" --validator "$validator" --tight \
    --out "$d/official-$release" >"$d/official-$release.log" 2>&1 || test -s "$d/official-$release/report.json"
  tail -1 "$d/official-$release.log"
done
# Every edition works with the JS engine (FORMAT-COMPAT.md). This script is run under the
# heavy-run lock, so the check does not take it again (--lock '').
timeout 1800 python3 tools/js_edition_compat.py --manifest config/replay.t1.local.json --out "$d/js-compat" \
  --server "$d/server" --lock '' ${JS_CHECKOUT:+--js "$JS_CHECKOUT"} >"$d/js-compat.log" 2>&1 \
  || echo "js edition compatibility FAILED: see $d/js-compat/report.txt" >&2
tail -1 "$d/js-compat.log"
rm -rf "$d/tmp" "$d"/publisher-*/tmp
echo "run complete: $d"
# Two further inputs of tools/status_report.py are made separately, after this script has stopped the server:
#   cargo test --release --locked --all-targets              > "$d/tests.log";         echo "exit $?" >> "$d/tests.log"
#   cargo test --release --locked --all-targets -- --ignored > "$d/tests-ignored.log"; echo "exit $?" >> "$d/tests-ignored.log"
#   mkdir -p "$d/probes" && tools/feature_probes.sh "$d" > "$d/probes/probes.txt"
