#!/usr/bin/env python3
"""mkman-hs.py OUT_DIR PORT -- manifests for the Health Samurai tx-benchmark data set, from the replay manifest (mkman.py):
SNOMED CT International 20260701 (default), US 20260901, UK 20261021, LOINC 2.82, RxNorm 03022026, and the benchmark's
packages (US Core 6.1.0, VSAC 0.24.0, IPS 2.0.0, PHIN VADS 0.12.0; THO is the replay manifest's 7.5.0). Writes
OUT_DIR/manifest.json (Rust: everything), OUT_DIR/manifest-js.json (the same without the extra packages, for
js_oracle.prepare) and OUT_DIR/packages.json (the extra package directories, which js171.py adds as npm: sources)."""
import hashlib, json, os, subprocess, sys
def digest(d):
    """The package-directory digest the Rust manifest states (src/manifest.rs verify): over the terminology files
    in name order, the file name, a zero byte and the file's SHA-256."""
    sub = os.path.join(d, 'package'); d = sub if os.path.isdir(sub) else d
    h = hashlib.sha256()
    for n in sorted((n for n in os.listdir(d) if n.endswith('.json') and
                     n.startswith(('ValueSet-', 'CodeSystem-', 'ConceptMap-', 'Bundle-'))), key=os.fsencode):
        f = os.path.join(d, n)
        if os.path.isfile(f):
            h.update(os.fsencode(n) + b'\0' + hashlib.sha256(open(f, 'rb').read()).digest())
    return h.hexdigest()
from pathlib import Path
out, port = Path(sys.argv[1]), sys.argv[2]
subprocess.run([sys.executable, str(Path.home() / 'hobby/.agent-scratch/fhirsmith-next/task150/scripts/mkman.py'),
                str(out / 'manifest-js.json'), port], check=True)
m = json.loads((out / 'manifest-js.json').read_text())
keep = ('sct-intl-20260701.db', 'sct-us-20260901.db', 'sct-uk-20261021.db', 'loinc-2.82.db', 'rxnorm-03022026.db')
m['editions'] = [e for e in m['editions'] if json.dumps(e).split('editions-t1/')[1].split('"')[0] in keep]
assert len(m['editions']) == len(keep), m['editions']
m.pop('global_supplements', None)
m['resources'] = [r for r in m['resources'] if 'loinc-supplement-uz' not in json.dumps(r)]
(out / 'manifest-js.json').write_text(json.dumps(m, indent=1))
pk = [str(Path.home() / '.fhir/packages' / n) for n in
      ('hl7.fhir.us.core#6.1.0', 'us.nlm.vsac#0.24.0', 'hl7.fhir.uv.ips#2.0.0', 'us.cdc.phinvads#0.12.0')]
(out / 'packages.json').write_text(json.dumps(pk))
m['resources'] = m['resources'] + [{'path': p, 'sha256': digest(p)} for p in pk]
(out / 'manifest.json').write_text(json.dumps(m, indent=1))
