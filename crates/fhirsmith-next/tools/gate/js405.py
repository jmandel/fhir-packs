#!/usr/bin/env python3
"""usage: js405.py PORT OUTDIR MANIFEST CHECKOUT -- JS sqlite-v2 checkout configured by tools/js_oracle.py (of the
checkout containing this script) from MANIFEST; runs until killed. The CPT file is copied from JS_CPT (default
~/hobby/.agent-scratch/chaos-data/tc/CodeSystem-cpt-2023.db, the manifest's own file) rather than linked. The package
cache is JS_PACKAGE_CACHE (default $FHIRSMITH_SSD_CAS/js-pkgcache: pre-warmed R3/R4/R5 core packages,
hl7.terminology#7.5.0 and hl7.terminology.r5#7.5.0).
Preloads: loopback-only and loopback-bind of the harness (HARNESS/../common, HARNESS as replay.sh), and
tools/js_compat_offline_core.cjs (FHIR core versions pinned; it finds package-manager.js where the checkout has it).
HOME is OUTDIR/home, so nothing writes under ~/.fhir; blocked hosts are logged in OUTDIR/net-block.log."""
import os
import signal
import subprocess
import sys
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import js_oracle
from tx_harness import paths

SCRATCH = Path(os.environ.get("GATE_SCRATCH", str(paths.fhirsmith_scratch())))
CPT = paths.cpt_source_path()  # copied: the JS run may write beside it
PKG_CACHE = Path(os.environ.get("JS_PACKAGE_CACHE", str(paths.js_pkgcache_src())))

port, out, man, js = (
    int(sys.argv[1]),
    Path(sys.argv[2]).resolve(),
    Path(sys.argv[3]).resolve(),
    Path(sys.argv[4]).resolve(),
)
REL = os.environ.get("JS_RELEASE", "r4")
out.mkdir(parents=True)
common = paths.harness_common_dir()
preloads = (
    common / "loopback-only.cjs",
    paths.offline_core_preload(),
    common / "loopback-bind.cjs",
)
env = js_oracle.prepare(
    REL,
    port,
    out,
    man,
    js,
    package_cache=PKG_CACHE,
    cpt_copy_path=CPT,
    preloads=preloads,
)
(out / "home").mkdir()
env["HOME"] = str(out / "home")
env["FHIRSMITH_NET_BLOCK_LOG"] = str(out / "net-block.log")
proc = subprocess.Popen(
    [str(paths.node_bin()), "--max-old-space-size=8192", "server.js"],
    cwd=js,
    env=env,
)
signal.signal(signal.SIGTERM, lambda *a: (proc.terminate(), proc.wait(), sys.exit(0)))
proc.wait()
