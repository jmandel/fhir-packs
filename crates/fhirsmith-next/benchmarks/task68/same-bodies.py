#!/usr/bin/env python3
"""same-bodies.py BASE_A BASE_B PACKAGE_DIR [N]: ask two servers for the same value sets
of a package (search by url, read by id, summary, elements, expand, validate-code)
and report any response whose bytes differ. Every Nth ValueSet file is used (default 20)."""
import json, os, sys, urllib.parse, urllib.request, urllib.error

a, b, pkg = sys.argv[1:4]
step = int(sys.argv[4]) if len(sys.argv) > 4 else 20
def get(base, path):
    try:
        with urllib.request.urlopen(urllib.request.Request(base + path, headers={"accept": "application/fhir+json"}), timeout=60) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()
files = sorted(f for f in os.listdir(pkg + "/package") if f.startswith("ValueSet-") and f.endswith(".json"))
asked = differ = with_rows = 0
for f in files[::step]:
    vs = json.load(open(f"{pkg}/package/{f}"))
    url = urllib.parse.quote(vs["url"], safe="")
    rows = (vs.get("expansion") or {}).get("contains") or []
    with_rows += bool(rows)
    paths = [f"/r4/ValueSet?url={url}", f"/r4/ValueSet?url={url}&_summary=true",
             f"/r4/ValueSet?url={url}&_elements=expansion,compose", f"/r4/ValueSet/$expand?url={url}&count=20",
             f"/r4/ValueSet/$expand?url={url}&count=5&offset=3&filter=a"]
    if rows:
        c = rows[len(rows) // 2]
        paths.append(f"/r4/ValueSet/$validate-code?url={url}&system={urllib.parse.quote(c.get('system',''), safe='')}&code={urllib.parse.quote(c.get('code',''), safe='')}")
    status, body = get(a, paths[0])
    try:
        for e in json.loads(body).get("entry", [])[:1]:
            rid = e["resource"]["id"]
            paths += [f"/r4/ValueSet/{rid}", f"/r4/ValueSet/{rid}?_summary=true", f"/r4/ValueSet/{rid}/$expand?count=3"]
    except Exception:
        pass
    for p in paths:
        ra, rb = get(a, p), get(b, p)
        ra, rb = (ra[0], ra[1].replace(a.encode(), b"BASE")), (rb[0], rb[1].replace(b.encode(), b"BASE"))
        asked += 1
        if ra != rb:
            # expansion identifiers and timestamps are per-call
            ja, jb = (json.loads(x[1]) for x in (ra, rb))
            for j in (ja, jb):
                if isinstance(j.get("expansion"), dict) and "$expand" in p:
                    j["expansion"].pop("identifier", None); j["expansion"].pop("timestamp", None)
            if (ra[0], json.dumps(ja)) != (rb[0], json.dumps(jb)):
                differ += 1
                print("DIFFERS", p, ra[0], rb[0], len(ra[1]), len(rb[1]))
print(f"{pkg}: {len(files[::step])} value sets ({with_rows} with stored rows), {asked} requests, {differ} differ")
