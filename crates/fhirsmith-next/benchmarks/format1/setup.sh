#!/bin/bash
# usage: setup.sh WORKDIR
# The task 56 shared catalog (SNOMED CT International 20260701, LOINC 2.82, RxNorm 03022026, seven packages)
# on tx-terminology/1 files: writes WORKDIR/manifest-shared-t1.json for the Rust server and
# WORKDIR/js-t1/{library.yml,terminology-cache} for the JS engine of redesign/405 (cut-spike).
# The v5 side uses runs/task56/manifest-shared.json unchanged.
set -euo pipefail
W=$(realpath -m "$1"); mkdir -p "$W"
S=$HOME/hobby/.agent-scratch/fhirsmith-next
T1=$S/editions-t1
python3 -I - "$S/runs/task56/manifest-shared.json" "$W/manifest-shared-t1.json" "$T1" <<'PY'
import hashlib, json, sys
src, out, t1 = sys.argv[1:4]
m = json.load(open(src))
def sha(p):
    h = hashlib.sha256()
    with open(p, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''): h.update(b)
    return h.hexdigest()
m['editions'] = [{'path': f'{t1}/{n}', 'sha256': sha(f'{t1}/{n}')}
                 for n in ('sct-intl-20260701.db', 'rxnorm-03022026.db', 'loinc-2.82.db')]
json.dump(m, open(out, 'w'), indent=1)
# EX04 at 50 clients (ex04_k6.py): the 2026-11-18 manifest without the UK 20230412 edition (deleted file),
# on its v5 files and on the tx-terminology/1 files of the same releases
e = json.load(open(src.replace('task56/manifest-shared.json', 'agenda-perf-finish/integration-manifest-integrated-off.json')))
e['editions'] = [x for x in e['editions'] if 'sct-uk-' not in x['path']]
json.dump(e, open(out.replace('manifest-shared-t1.json', 'manifest-ex04-v5.json'), 'w'), indent=1)
e['editions'] = [{'path': f'{t1}/{n}', 'sha256': sha(f'{t1}/{n}')} for n in
                 ('sct-intl-20260701.db', 'rxnorm-03022026.db', 'sct-us-20250901.db', 'loinc-2.82.db')]
json.dump(e, open(out.replace('manifest-shared-t1.json', 'manifest-ex04-t1.json'), 'w'), indent=1)
PY
J=$W/js-t1; C=$J/terminology-cache
if [ ! -d "$C" ]; then
  mkdir -p "$C"
  A=$S/runs/agenda-measure-js/data-b/terminology-cache
  for p in 'hl7.fhir.r4.core#4.0.1' 'hl7.terminology#7.0.1' 'hl7.fhir.us.core#6.1.0' 'us.nlm.vsac#0.24.0' \
           'hl7.fhir.uv.ips#2.0.0' 'us.cdc.phinvads#0.12.0' 'hl7.fhir.uv.ips#1.1.0'; do
    cp -a --reflink=auto "$A/$p" "$C/$p"
  done
  for n in sct-intl-20260701.db rxnorm-03022026.db loinc-2.82.db; do ln -s "$T1/$n" "$C/$n"; done
fi
cat > "$J/library.yml" <<'YML'
base:
  url: http://127.0.0.1:9

sources:
  - internal:lang
  - internal:country
  - ucum:tx/data/ucum-essence.xml
  - snomed-v2!:sct-intl-20260701.db
  - loinc-v2!:loinc-2.82.db
  - rxnorm-v2:rxnorm-03022026.db
  - npm:hl7.fhir.r4.core#4.0.1
  - npm:hl7.terminology#7.0.1
  - npm:hl7.fhir.us.core#6.1.0
  - npm:us.nlm.vsac#0.24.0
  - npm:hl7.fhir.uv.ips#2.0.0
  - npm:us.cdc.phinvads#0.12.0
  - npm:hl7.fhir.uv.ips#1.1.0
YML
echo "$W"
