#!/usr/bin/env python3
"""same-validates.py BASE_A BASE_B PACKAGE_DIR [N]: validate codes taken from the stored
expansions of every Nth value set of a package on two servers (in the value set, with a
wrong display, with a display language, against the code system alone, and as one batch)
and report any answer whose bytes differ."""
import json, os, sys, urllib.parse, urllib.request, urllib.error
from concurrent.futures import ThreadPoolExecutor

a, b, pkg = sys.argv[1:4]
step = int(sys.argv[4]) if len(sys.argv) > 4 else 10
q = lambda s: urllib.parse.quote(s or "", safe="")
def call(base, path, body=None):
    req = urllib.request.Request(base + path, data=body and json.dumps(body).encode(),
                                 headers={"accept": "application/fhir+json", "content-type": "application/fhir+json"})
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            return r.status, r.read().replace(base.encode(), b"BASE")
    except urllib.error.HTTPError as e:
        return e.code, e.read().replace(base.encode(), b"BASE")
files = sorted(f for f in os.listdir(pkg + "/package") if f.startswith("ValueSet-") and f.endswith(".json"))
def one(f):
    vs = json.load(open(f"{pkg}/package/{f}"))
    rows = (vs.get("expansion") or {}).get("contains") or []
    if not rows:
        return 0, [], set()
    url, picks = q(vs["url"]), [rows[i * (len(rows) - 1) // 3] for i in range(4)]
    reqs, systems = [], set()
    for c in picks:
        s, code = q(c.get("system")), q(c.get("code"))
        systems.add(c.get("system"))
        reqs += [(f"/r4/ValueSet/$validate-code?url={url}&system={s}&code={code}", None),
                 (f"/r4/ValueSet/$validate-code?url={url}&system={s}&code={code}&display=wrong", None),
                 (f"/r4/ValueSet/$validate-code?url={url}&system={s}&code={code}&displayLanguage=es&display={q(c.get('display'))}", None),
                 (f"/r4/CodeSystem/$validate-code?url={s}&code={code}&display={q(c.get('display'))}", None),
                 (f"/r4/CodeSystem/$validate-code?url={s}&code={code}&activeOnly=true", None)]
    batch = {"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": vs["url"]}] + [
        {"name": "validation", "resource": {"resourceType": "Parameters", "parameter": [
            {"name": "system", "valueUri": c.get("system", "")}, {"name": "code", "valueCode": c.get("code", "")}]}} for c in picks]}
    reqs.append(("/r4/ValueSet/$batch-validate-code", batch))
    bad = []
    for path, body in reqs:
        ra, rb = call(a, path, body), call(b, path, body)
        if ra != rb:
            bad.append(path)
    return len(reqs), bad, systems
asked, differ, systems = 0, 0, set()
with ThreadPoolExecutor(4) as pool:
    for n, bad, seen in pool.map(one, files[::step]):
        asked += n; differ += len(bad); systems |= seen
        for path in bad[:2]:
            print("DIFFERS", path)
print(f"{pkg}: {len(files[::step])} value sets, {asked} requests, {differ} differ; systems: {sorted(s for s in systems if s)}")
