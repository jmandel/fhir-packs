#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
run_name=${1:-}
mode=${2:-replay}
release=${FHIRSMITH_RELEASE:-r4}
if [[ "$release" != r4 && "$release" != r5 ]]; then
  echo 'FHIRSMITH_RELEASE must be r4 or r5' >&2
  exit 2
fi
if [[ ! "$run_name" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] ||
   [[ "$mode" != official && ( $# -gt 2 || ( "$mode" != replay && "$mode" != full ) ) ]]; then
  echo 'Usage: bash tools/run_release_replay.sh RUN_NAME [full | official [SUITE ...]]' >&2
  exit 2
fi
runs_dir="${FHIRSMITH_RUNS:-$(cd .. && pwd)/.agent-scratch/fhirsmith-next/runs}"
mkdir -p "$runs_dir"
outdir="$(cd "$runs_dir" && pwd)/$run_name"
mkdir "$outdir"
mkdir "$outdir/tmp"
export TMPDIR="$outdir/tmp"
cargo build --release --locked >"$outdir/build.log" 2>&1
cp target/release/fhirsmith-next "$outdir/server"
python3 - "$outdir" "$mode" "${@:3}" <<'PY'
import json,sys
from pathlib import Path
here=Path('config').resolve()
m=json.loads((here/'replay.t1.local.json').read_text())
for name in ('session_db','supplement_index_dir'):
 if name in m:m[name]=str((here/m[name]).resolve())
m['session_db']=':memory:'
import os
port=int(os.environ.get("FHIRSMITH_REPLAY_PORT","19873"))
m['listen']=f'127.0.0.1:{port}'
if sys.argv[2] == 'official':
 version = os.environ.get('FHIRSMITH_SCT_DEFAULT')
 if not version and os.environ.get('FHIRSMITH_OFFICIAL_PROFILE', 'local') == 'local' and {'bugs', 'tx.fhir.org'}.intersection(sys.argv[3:]):
  version = 'http://snomed.info/sct/900000000000207008/version/20260701'
 if version:
  m.setdefault('default_code_system_versions', {})['http://snomed.info/sct'] = version
def paths(obj):
 if isinstance(obj,str):return str(here/obj)
 return {k:(paths(v) if k in ('path','source','receipt') else v) for k,v in obj.items()}
for k in ('resources','r5_resources','editions'):
 if k in m:m[k]=list(map(paths,m[k]))
for k in ['language_registry','media_type_registry','ucum_essence','ucum_common_enumeration']:
 if k in m:m[k]=paths(m[k])
(Path(sys.argv[1])/'manifest.json').write_text(json.dumps(m))
PY
base="http://127.0.0.1:${FHIRSMITH_REPLAY_PORT:-19873}"
"$outdir/server" --manifest "$outdir/manifest.json" >"$outdir/server.log" 2>&1 &
srv=$!
trap 'kill "$srv" 2>/dev/null || true' EXIT
ready=false
for i in $(seq 1 240); do
 kill -0 "$srv" || { cat "$outdir/server.log"; exit 1; }
 if curl -fsS "$base/$release/metadata" -o /dev/null 2>/dev/null; then ready=true; break; fi
 sleep .25
done
if [[ "$ready" != true ]]; then
 echo "Server did not become ready at $base/$release" >&2
 exit 1
fi
sha256sum "/proc/$srv/exe" >"$outdir/binary.sha256"
# The official suite runner: validator 7.0.6, compared in tight mode as the validator's server mode and
# FHIRsmith's CI do (docs/history/OFFICIAL-SUITE-FAILURES.md, Task 73).
validator="${FHIRSMITH_VALIDATOR:-../.agent-scratch/fhirsmith-next/validator/7.0.6/validator_cli.jar}"
# The local clinical profile evaluates CPT pages against its installed 2023 source.
# Use the raw published profile to reproduce the external cap fixture unchanged.
cpt_args=()
if [[ "$mode" != replay && "${FHIRSMITH_OFFICIAL_PROFILE:-local}" == local ]]; then
 catalog=$(python3 - "$outdir/manifest.json" <<'PYSQL'
import json, sys
from pathlib import Path
editions = json.load(open(sys.argv[1]))["editions"]
print(next((e["path"] for e in editions if Path(e["path"]).name in ("CodeSystem-cpt-2023.db", "cpt-2023-t1.db")), ""))
PYSQL
 )
 if [[ -n "$catalog" ]]; then cpt_args=(--native-cpt-catalog "$catalog"); fi
fi
if [[ "$mode" == official ]]; then
 shift 2
 suites=()
 if (( $# )); then suites=(--suites "$@"); fi
 python3 tools/ecosystem_official.py --url "$base/$release" --validator "$validator" --tight --out "$outdir" "${suites[@]}" "${cpt_args[@]}"
 exit
fi
t=../.agent-scratch/igcorpus/corpus/calls
b=../.agent-scratch/engine-pr-draft/replay/builds.txt
if [[ "$release" == r5 ]]; then
 python3 - "$t" "$b" "$outdir/builds.txt" <<'PYSELECT'
import gzip, json, sys
from pathlib import Path
from urllib.parse import urlsplit
transcripts, original, subset = map(Path, sys.argv[1:])
with subset.open("w") as out:
 for build in original.read_text().splitlines():
  with gzip.open(transcripts / (build.replace("/", "_") + ".ndjson.gz"), "rt") as rows:
   if any(urlsplit(json.loads(row)["url"]).path.startswith("/r5/") for row in rows):
    print(build, file=out)
if not subset.stat().st_size:
 raise ValueError("No R5 transcripts in the selected builds")
PYSELECT
 b="$outdir/builds.txt"
fi
python3 tools/replay_r4_report.py capture ../fhirsmith-harness/replay candidate --format transcript --log "$t:$b" --target "$base" --fhir "$release" --session client --pace serial --timeout 35 --out "$outdir"
if [[ -d ../.agent-scratch/igcorpus/data/qatx ]]; then
 python3 tools/recover_publisher_metadata.py "$t" "$b" ../.agent-scratch/igcorpus/data/qatx "$outdir/reference" --release "$release"
 t="$outdir/reference"
fi
python3 tools/replay_r4_report.py compare "$outdir/candidate" "$t" "$b" >"$outdir/report.json"
python3 tools/adjudicate_publisher.py "$outdir/candidate" "$t" "$b" --ledger "$outdir/ledger.jsonl" >"$outdir/groups.txt"
if [[ "$mode" == full ]]; then
 python3 tools/acceptance.py --base "$base/$release" >"$outdir/acceptance.log"
 python3 tools/ecosystem_official.py --url "$base/$release" --validator "$validator" --tight --out "$outdir/official" "${cpt_args[@]}"
fi
