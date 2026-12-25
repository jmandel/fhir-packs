#!/usr/bin/env python3
"""Start upstream FHIRsmith (checkout given) on loopback with the fuzz harness's data wiring. Prints base URL, stays up."""
import sys, time, signal
from pathlib import Path
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path.home() / "hobby/fhirsmith-next-wt-upstream-parity/tools"))
from upstream_fuzz import server_pair as sp
checkout, dest, release, port, profile = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], int(sys.argv[4]), sys.argv[5]
proc, base = sp.start_js_server(dest, release, sp.default_matched_editions(profile), port=port, js_checkout=checkout)
print("READY", base, "pid", proc.pid, flush=True)
signal.signal(signal.SIGTERM, lambda *a: (proc.terminate(), sys.exit(0)))
proc.wait()
