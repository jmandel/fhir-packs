#!/usr/bin/env python3
"""Send the supplement workload once to the JS engine (FHIRsmith redesign/405, read-only
checkout) configured with the same editions and installed supplements, and compare the
answers' content with a Rust run kept with --keep-bodies.

    benchmarks/supplements/js_compare.py --work DIR --rust RUN --out OUT [--js CHECKOUT]

The JS server is set up by tools/js_oracle.py (`prepare`). Compared per request: HTTP
status; for expansions the codes in order, total, `used-supplement` and
`valueset-unclosed`; for validation `result`; for a batch the results in order; for lookup
the display and the x-review property. Message texts and formatting are not compared.
"""
import argparse
import gzip
import http.client
import json
import socket
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
import js_oracle  # noqa: E402

# js_oracle finds the scratch tree beside its checkout; a worktree may live elsewhere.
_HOBBY = Path.home() / "hobby"
js_oracle.SCRATCH = _HOBBY / ".agent-scratch"
js_oracle.RUNS = js_oracle.SCRATCH / "fhirsmith-next/runs"
js_oracle.DEFAULT_JS = js_oracle.SCRATCH / "engine-pr-fixes/cut-spike"
js_oracle.PACKAGE_CACHE = js_oracle.RUNS / "r5-reference-01/terminology-cache"
js_oracle.HARNESS = _HOBBY / "fhirsmith-harness/replay"


def features(status, b):
    f = {"status": status}
    if not isinstance(b, dict):
        return f
    rt = b.get("resourceType")
    if rt == "ValueSet":
        e = b.get("expansion", {})
        f["codes"] = [c.get("code") for c in e.get("contains", [])]
        f["total"] = e.get("total")
        f["used-supplement"] = sorted(p.get("valueUri") or p.get("valueCanonical") or "" for p in e.get("parameter", [])
                                      if p["name"] == "used-supplement")
        f["unclosed"] = any("valueset-unclosed" in x.get("url", "") for x in e.get("extension", []))
    elif rt == "Parameters":
        ps = b.get("parameter", [])
        if any(p["name"] == "validation" for p in ps):
            f["results"] = [next((q.get("valueBoolean") for q in p["resource"].get("parameter", [])
                                  if q["name"] == "result"), None) for p in ps if p["name"] == "validation"]
        else:
            f["result"] = next((p.get("valueBoolean") for p in ps if p["name"] == "result"), None)
            f["display"] = next((p.get("valueString") for p in ps if p["name"] == "display"), None)
            f["x-review"] = [q.get("valueCode") for p in ps if p["name"] == "property"
                             for q in p.get("part", []) if q["name"] == "value"
                             and any(z.get("valueCode") == "x-review" for z in p.get("part", []) if z["name"] == "code")]
    return f


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--rust", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--exclude", default="500000", help="skip requests (and installed supplements) whose name has this")
    ap.add_argument("--js", type=Path, default=js_oracle.DEFAULT_JS,
                    help="JS checkout to run (read-only; default: the sqlite-v2 engine of tools/js_oracle.py)")
    a = ap.parse_args()
    out = a.out.resolve()
    out.mkdir(parents=True)
    m = json.loads((a.work / "manifest.json").read_text())
    m["editions"] = [{"path": p} for p in m["editions"]]
    m["resources"] = [{"path": p} for p in m["resources"] if a.exclude not in p]
    (out / "rust-manifest.json").write_text(json.dumps(m))
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    env = js_oracle.prepare("r4", port, out, out / "rust-manifest.json", a.js)
    log = (out / "server.log").open("w")
    proc = subprocess.Popen(["nice", str(js_oracle.NODE), "--max-old-space-size=8192", "server.js"],
                            cwd=a.js, env=env, stdout=log, stderr=log)
    rust = {}
    for line in gzip.open(a.rust / "bodies.ndjson.gz", "rt"):
        r = json.loads(line)
        rust[r["name"]] = features(r["status"], r["body"])
    reqs = [r for r in json.loads((a.work / "requests.json").read_text()) if a.exclude not in r["name"]]
    try:
        t0 = time.time()
        while True:
            if proc.poll() is not None:
                sys.exit(f"JS exited at start; see {out}/server.log")
            if time.time() - t0 > 600:
                sys.exit("JS not ready in 600 s")
            try:
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
                c.request("GET", "/r4/metadata")
                if c.getresponse().status == 200:
                    break
            except OSError:
                pass
            time.sleep(0.5)
        rows = []
        kept = gzip.open(out / "bodies.ndjson.gz", "wt")
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
        for r in reqs:
            body = (a.work / "bodies" / f"{r['name']}.json").read_bytes()
            try:
                conn.request("POST", r["path"], body=body, headers={"Content-Type": "application/fhir+json",
                                                                    "Accept": "application/fhir+json"})
                resp = conn.getresponse()
                raw, status = resp.read(), resp.status
                js = json.loads(raw)
            except Exception as e:  # noqa: BLE001 - recorded
                status, js = -1, str(e)
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
            kept.write(json.dumps({"name": r["name"], "status": status, "body": js}) + "\n")
            f = features(status, js)
            rs = rust.get(r["name"], {})
            diff = sorted(k for k in set(f) | set(rs) if f.get(k) != rs.get(k))
            rows.append({"name": r["name"], "same": not diff, "differs_in": diff, "js": f, "rust": rs})
        kept.close()
        (out / "compare.jsonl").write_text("".join(json.dumps(x) + "\n" for x in rows))
        print(f"{sum(x['same'] for x in rows)} of {len(rows)} requests agree on the compared content")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            proc.kill()


if __name__ == "__main__":
    main()
