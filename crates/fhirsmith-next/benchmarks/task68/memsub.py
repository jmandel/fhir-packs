#!/usr/bin/env python3
"""memsub.py BIN: start BIN with subsets of the task 56 manifest; print start time and memory. Port 19894."""
import json, os, subprocess, sys, time
R = os.path.expanduser("~/hobby/.agent-scratch/fhirsmith-next/runs/task68")
m0 = json.load(open(os.path.expanduser("~/hobby/.agent-scratch/fhirsmith-next/runs/task56/manifest-shared.json")))
BIN = sys.argv[1]
only = sys.argv[2:]
variants = [("all", m0["resources"], m0["editions"]), ("nothing", [], []),
            ("resources-only", m0["resources"], []), ("editions-only", [], m0["editions"])]
for r in m0["resources"]:
    variants.append(("pkg " + os.path.basename(r), [r], []))
for e in m0["editions"]:
    variants.append(("ed " + os.path.basename(e["path"]), [], [e]))
def status(pid):
    d = {}
    for line in open(f"/proc/{pid}/status"):
        if line.startswith(("VmRSS", "RssAnon", "RssFile", "VmHWM")):
            d[line.split(":")[0]] = int(line.split()[1]) // 1024
    return d
for name, res, eds in variants:
    if only and not any(o in name for o in only): continue
    run = f"{R}/mem/run"; os.makedirs(run, exist_ok=True)
    for f in os.listdir(run):
        if f.startswith("session.sqlite"): os.remove(f"{run}/{f}")
    m = dict(m0, listen="127.0.0.1:19894", session_db=f"{run}/session.sqlite", resources=res, editions=eds)
    json.dump(m, open(f"{run}/manifest.json", "w"))
    t0 = time.time()
    p = subprocess.Popen([BIN, "--manifest", f"{run}/manifest.json", "--answer-reuse", "off"],
                         stdout=open(f"{run}/server.log", "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                         env=dict(os.environ, TMPDIR=f"{R}/tmp"))
    try:
        ok = False
        while time.time() - t0 < 120:
            c = subprocess.run(["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", "-m", "3", "http://127.0.0.1:19894/r4/metadata"], capture_output=True, text=True).stdout
            if c == "200": ok = True; break
            if p.poll() is not None: break
            time.sleep(0.05)
        print(f"{name:45s} ok={ok} start {time.time()-t0:5.1f}s {status(p.pid) if ok else open(run+'/server.log').read()[-300:]}", flush=True)
    finally:
        p.terminate()
        try: p.wait(20)
        except Exception: p.kill()
