#!/usr/bin/env python3
"""Inputs-held check. usage: preflight.py LISTS.json OUT.json name=base ..."""
import json, sys, urllib.parse, collections
from lib56 import Client, inputs_of, op_of
lists = json.load(open(sys.argv[1]))["lists"]
servers = dict(a.split("=", 1) for a in sys.argv[3:])
need = collections.defaultdict(lambda: collections.defaultdict(list))  # input -> (case,pool) -> wires
for l in lists:
    for w in l["L"] + l["L2"]:
        for inp in inputs_of(l["case"], w):
            need[inp][(l["case"], l["pool"])].append(w)
print("distinct inputs", len(need), collections.Counter(t for t, _ in need), flush=True)
res = {}
for name, base in servers.items():
    c = Client(base, 30)
    held = {}
    for (typ, url), uses in sorted(need.items()):
        _, st, body = c.send({"path": f"/{typ}?url={urllib.parse.quote(url, safe='')}&_summary=true&_count=1"})
        how = None
        try:
            j = json.loads(body) if st == 200 else {}
            if (j.get("total") or 0) >= 1 or j.get("entry"):
                how = "search"
        except Exception:
            pass
        if not how:
            tried = 0
            for ws in uses.values():
                for w in ws[:3]:
                    tried += 1
                    _, st2, _b = c.send(w)
                    if st2 == 200:
                        how = "request"
                        break
                if how or tried >= 6:
                    break
        held[f"{typ} {url}"] = how
    res[name] = held
    miss = [k for k, v in held.items() if not v]
    print(name, "held", len(held) - len(miss), "by search", sum(v == "search" for v in held.values()),
          "by request", sum(v == "request" for v in held.values()), "missing", len(miss), flush=True)
per_case = {}
for l in lists:
    key = f"{l['case']} {l['pool']}"
    ins = set()
    for w in l["L"] + l["L2"]:
        ins.update(f"{t} {u}" for t, u in inputs_of(l["case"], w))
    per_case[key] = {n: {"inputs": len(ins), "missing": sorted(i for i in ins if not res[n][i])} for n in servers}
json.dump({"held": res, "per_case": per_case}, open(sys.argv[2], "w"), indent=1)
for key, v in per_case.items():
    print(key, " ".join(f"{n}:{len(d['missing'])}/{d['inputs']}" for n, d in v.items()))
