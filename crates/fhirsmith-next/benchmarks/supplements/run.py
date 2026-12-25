#!/usr/bin/env python3
"""Run the supplement workload against one server binary and record answers and timings.

    benchmarks/supplements/run.py --work DIR --binary BIN --out OUT [--repeats 3] [--warm 4]
        [--reuse off] [--port 18787] [--only REGEX] [--lock FILE]

Each repeat starts a fresh server (manifest DIR/manifest.json, answer reuse as given), sends
every request once in workload order ("first": the first time this process sees the
request; earlier requests may have warmed shared edition pages), then sends the whole list
--warm more times ("warm"). Per request it records the status, the digest of the
normalised body (expansion identifier and timestamp, uuids and timings removed), the client
time in ms, and the server's peak resident memory while the request ran (VmHWM after
resetting it through /proc/PID/clear_refs). The whole run holds --lock.
"""
import argparse
import fcntl
import gzip
import hashlib
import http.client
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def norm(v):
    if isinstance(v, dict):
        return {k: ("<ts>" if k in ("timestamp", "date") and isinstance(x, str) and "T" in x else norm(x))
                for k, x in v.items() if k != "identifier" or not isinstance(x, str)}
    if isinstance(v, list):
        return [norm(x) for x in v]
    if isinstance(v, str):
        return re.sub(r"in \d+ microseconds", "in N microseconds", UUID.sub("<uuid>", v))
    return v


def rss(pid, key):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith(key):
            return int(line.split()[1]) // 1024  # MiB
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--binary", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--repeats", type=int, default=3)
    ap.add_argument("--warm", type=int, default=4)
    ap.add_argument("--reuse", default="off")
    ap.add_argument("--port", type=int, default=18787)
    ap.add_argument("--only", default=None, help="regex over request names")
    ap.add_argument("--lock", type=Path, default=Path.home() / "hobby/.agent-scratch/fhirsmith-next/heavy.lock")
    ap.add_argument("--timeout", type=int, default=120, help="per request, seconds")
    ap.add_argument("--keep-bodies", action="store_true", help="store each first-pass body (gzip)")
    a = ap.parse_args()
    reqs = json.loads((a.work / "requests.json").read_text())
    if a.only:
        reqs = [r for r in reqs if re.search(a.only, r["name"])]
    bodies = {r["name"]: (a.work / "bodies" / f"{r['name']}.json").read_bytes() for r in reqs}
    out = a.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    manifest = json.loads((a.work / "manifest.json").read_text())
    manifest["listen"] = f"127.0.0.1:{a.port}"
    (out / "manifest.json").write_text(json.dumps(manifest))
    digest = hashlib.sha256(a.binary.read_bytes()).hexdigest()
    lock = open(a.lock, "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    meta = {"binary": str(a.binary), "binary_sha256": digest, "reuse": a.reuse, "repeats": a.repeats,
            "warm": a.warm, "requests": len(reqs), "loadavg_before": os.getloadavg(), "started": time.time()}
    records = out / "records.jsonl"
    rec = records.open("w")
    kept = gzip.open(out / "bodies.ndjson.gz", "wt") if a.keep_bodies else None
    for rep in range(a.repeats):
        log = open(out / f"server-{rep}.log", "w")
        t0 = time.time()
        proc = subprocess.Popen([str(a.binary), "--manifest", str(out / "manifest.json"), "--answer-reuse", a.reuse],
                                stdout=log, stderr=subprocess.STDOUT)
        try:
            while True:
                if proc.poll() is not None:
                    sys.exit(f"server exited at start, see {out}/server-{rep}.log")
                if time.time() - t0 > 900:
                    sys.exit("server not ready in 900 s")
                try:
                    c = http.client.HTTPConnection("127.0.0.1", a.port, timeout=2)
                    c.request("GET", "/r4/metadata")
                    c.getresponse().read()
                    break
                except OSError:
                    time.sleep(0.25)
            ready = time.time() - t0
            start_rss = rss(proc.pid, "VmRSS")
            print(f"repeat {rep}: ready in {ready:.1f} s, RSS {start_rss} MiB", flush=True)
            meta.setdefault("startup", []).append({"ready_s": ready, "rss_mib": start_rss})
            conn = http.client.HTTPConnection("127.0.0.1", a.port, timeout=a.timeout)
            for p in range(1 + a.warm):
                for r in reqs:
                    Path(f"/proc/{proc.pid}/clear_refs").write_text("5")
                    before = rss(proc.pid, "VmRSS")
                    t = time.perf_counter()
                    try:
                        conn.request("POST", r["path"], body=bodies[r["name"]],
                                     headers={"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"})
                        resp = conn.getresponse()
                        raw = resp.read()
                        status = resp.status
                    except Exception as e:  # noqa: BLE001 - a failed cell is recorded, not retried
                        raw, status = str(e).encode(), -1
                        conn = http.client.HTTPConnection("127.0.0.1", a.port, timeout=a.timeout)
                    ms = (time.perf_counter() - t) * 1000
                    hwm = rss(proc.pid, "VmHWM")
                    try:
                        body = norm(json.loads(raw))
                    except ValueError:
                        body = raw.decode(errors="replace")
                    canon = json.dumps(body, sort_keys=True, separators=(",", ":"))
                    rec.write(json.dumps({"rep": rep, "pass": p, "name": r["name"], "status": status, "ms": round(ms, 3),
                                          "hwm_mib": hwm, "rss_before_mib": before, "digest": hashlib.sha256(canon.encode()).hexdigest()[:16]}) + "\n")
                    if kept is not None and rep == 0 and p == 0:
                        kept.write(json.dumps({"name": r["name"], "status": status, "body": body}) + "\n")
                print(f"repeat {rep} pass {p} done", flush=True)
            meta.setdefault("end_rss", []).append(rss(proc.pid, "VmRSS"))
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=30)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            log.close()
    meta["finished"] = time.time()
    meta["loadavg_after"] = os.getloadavg()
    (out / "meta.json").write_text(json.dumps(meta, indent=1))
    if kept:
        kept.close()
    rec.close()


if __name__ == "__main__":
    main()
