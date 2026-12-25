#!/usr/bin/env python3
"""EX04 (VSAC value set expansion with a text filter) at 50 clients, as the 2026-11-18 measurement
(runs/agenda-perf-finish/time-integrated.py): the upstream k6 case wrapped by tools/measure/checked.js,
published and generated (nonrepeating) pools, every answer digest-checked against the oracle captured then
(runs/agenda-perf-finish/combined/<pool>.oracle.json), warm-up 3 s at 10 clients, then 15 s at 50 clients.
Rust answer reuse off; server on CPUs 0-2,6-8, k6 on 3-5,9-11; one server at a time, three fresh starts per arm.

usage: [K6=path/to/k6] ex04_k6.py WORK ARM=BINARY:MANIFEST ...      (the caller holds the heavy-run lock)
The manifests are the 11-18 manifest without the UK 20230412 edition (file deleted; EX04 does not use it)."""
import json, os, subprocess, sys, time
from pathlib import Path
from types import SimpleNamespace
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/measure"))
import run_matrix as bench  # noqa: E402

if os.environ.get("K6"):  # the k6 binary run_matrix names was removed in a disk cleanup
    bench.K6 = Path(os.environ["K6"])

RUNS = Path.home() / "hobby/.agent-scratch/fhirsmith-next/runs"
ORACLE = RUNS / "agenda-perf-finish/combined"
K6ROOT = RUNS / "agenda-measure-matrix1"
PORT = 54846
work = Path(sys.argv[1]).resolve(); work.mkdir(parents=True, exist_ok=True)
arms = [a.split("=", 1) for a in sys.argv[2:]]
args = SimpleNamespace(k6_cpus="3-5,9-11")


def mem(pid):
    d = {}
    for line in open(f"/proc/{pid}/status"):
        if line.startswith(("VmRSS", "VmHWM", "RssAnon", "RssFile")):
            d[line.split(":")[0]] = int(line.split()[1]) // 1024
    return d


for cycle in range(1, 4):
    for name, spec in (arms if cycle % 2 else arms[::-1]):
        binary, manifest = spec.split(":")
        m = json.load(open(manifest))
        m["listen"], m["session_db"] = f"127.0.0.1:{PORT}", str(work / f"session-{name}.sqlite")
        for f in work.glob(f"session-{name}.sqlite*"):
            f.unlink()
        mf = work / f"manifest-{name}.json"; mf.write_text(json.dumps(m, indent=1))
        t0 = time.time()
        proc = subprocess.Popen(["taskset", "-c", "0-2,6-8", binary, "--manifest", str(mf), "--answer-reuse", "off"],
                                stdout=open(work / f"server-{name}-{cycle}.log", "w"), stderr=subprocess.STDOUT,
                                env=dict(os.environ, FHIRSMITH_EXPANSION_ORDER="off"))
        try:
            if bench.wait_for(f"http://127.0.0.1:{PORT}/r4/metadata", 180, lambda: proc.poll() is None) is None:
                raise SystemExit(f"{name} did not start")
            start = {"startup_s": round(time.time() - t0, 2), "mem": mem(proc.pid), "load": open("/proc/loadavg").read().split()[0]}
            for pool in (["published", "nonrepeating"] if cycle % 2 else ["nonrepeating", "published"]):
                out = work / f"k6-{pool}-{name}-{cycle}.json"
                env = {"MODE": "timed", "VUS": "50", "ORACLE": str(ORACLE / f"{pool}.oracle.json")}
                url = f"http://127.0.0.1:{PORT}/r4"; log = work / "k6.log"; root = K6ROOT / f"k6-{pool}"
                rc = bench.k6(args, root, "EX04", url, env, ["--vus", "10", "--duration", "3s"], 90, log)
                rc2 = bench.k6(args, root, "EX04", url, {**env, "OUT": str(out)}, ["--vus", "50", "--duration", "15s"], 90, log)
                row = json.loads(out.read_text()) if out.exists() else {}
                row["_start"], row["_rc"] = start, [rc, rc2]
                out.write_text(json.dumps(row))
                print(cycle, name, pool, "p95", row.get("all", {}).get("p(95)"), "median", row.get("all", {}).get("med"),
                      "requests", row.get("requests"), "differed/checked", row.get("digest_differed"), row.get("digest_checked"),
                      "classes", {k: v.get("count") for k, v in row.get("classes", {}).items()}, flush=True)
        finally:
            proc.terminate(); proc.wait(30)
