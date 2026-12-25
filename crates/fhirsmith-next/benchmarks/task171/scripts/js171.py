#!/usr/bin/env python3
"""usage: js171.py PORT OUTDIR MANIFEST CHECKOUT -- JS sqlite-v2 configured by tools/js_oracle.py (as task150 js150.py).
JS_MODE=cluster: `node --max-old-space-size=8192 cluster.js` (its own worker count; the flag reaches every process);
else `node --max-old-space-size=8192 server.js`. JS_PACKAGES=FILE: a JSON list of package directories, each copied into
the data directory's package cache and added to library.yml as an npm: source. Runs until killed."""
import sys, subprocess, signal, os, json
from pathlib import Path
sys.path.insert(0, str(Path.home() / "hobby/fhirsmith-next/tools"))
import js_oracle
port, out, man, js = int(sys.argv[1]), Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve(), Path(sys.argv[4]).resolve()
out.mkdir(parents=True)
env = js_oracle.prepare("r4", port, out, man, js)
if os.environ.get("JS_PACKAGES"):
    lib = out / "library.yml"; text = lib.read_text()
    for p in map(Path, json.loads(Path(os.environ["JS_PACKAGES"]).read_text())):
        subprocess.run(["cp", "--reflink=auto", "-a", str(p.resolve()), str(out / "terminology-cache" / p.name)], check=True)
        text += f"  - npm:{p.name}\n"
    lib.write_text(text)
cmd = [str(js_oracle.NODE), "--max-old-space-size=8192", "cluster.js" if os.environ.get("JS_MODE") == "cluster" else "server.js"]
proc = subprocess.Popen(cmd, cwd=js, env=env)
signal.signal(signal.SIGTERM, lambda *a: (proc.terminate(), proc.wait(), sys.exit(0)))
proc.wait()
