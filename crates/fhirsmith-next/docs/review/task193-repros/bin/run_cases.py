#!/usr/bin/env python3
"""Send each case in a cases file to the local upstream server; save request/response; print a one-line observation."""
import sys, json, urllib.request, urllib.error, importlib.util
from pathlib import Path
BASE = {"r4": "http://127.0.0.1:18193/r4", "r5": "http://127.0.0.1:18194/r5"}
out = Path(sys.argv[2]); out.mkdir(parents=True, exist_ok=True)
spec = importlib.util.spec_from_file_location("cases", sys.argv[1]); m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
only = set(sys.argv[3:])
for c in m.CASES:
    if only and c["id"].split("-")[0] not in only and c["id"] not in only: continue
    url = BASE[c["rel"]] + c["path"]
    hdr = {"Accept": "application/fhir+json", **c.get("headers", {})}
    data = None
    if c.get("body") is not None:
        data = json.dumps(c["body"]).encode(); hdr["Content-Type"] = "application/fhir+json"
    req = urllib.request.Request(url, data=data, headers=hdr, method=c.get("method", "POST" if data else "GET"))
    try:
        with urllib.request.urlopen(req, timeout=120) as r: status, raw = r.status, r.read()
    except urllib.error.HTTPError as e: status, raw = e.code, e.read()
    try: j = json.loads(raw)
    except Exception: j = {"_raw": raw.decode("utf8", "replace")[:2000]}
    rec = {"id": c["id"], "rel": c["rel"], "method": req.get_method(), "path": c["path"], "headers": c.get("headers", {}), "body": c.get("body"), "status": status, "response": j, "note": c.get("note", "")}
    try: rec["observed"] = c["obs"](status, j)
    except Exception as e: rec["observed"] = f"obs-error {e!r}"
    (out / (c["id"] + ".json")).write_text(json.dumps(rec, indent=1))
    print(f'{c["id"]:12} {status} {rec["observed"]}')
