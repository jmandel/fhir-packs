#!/usr/bin/env python3
"""Answer differences of an untimed capture (run112.py answers) from the oracle, per case and pool.
usage: diffs.py ANSWERS.json [--examples N]"""
import json, sys, collections
ans = json.load(open(sys.argv[1]))
ex = int(sys.argv[sys.argv.index("--examples") + 1]) if "--examples" in sys.argv else 0
for l in ans["lists"]:
    items = l["L"] + l["L2"]
    bad = [it for it in items if it["differs"]]
    kinds = collections.Counter(k for it in bad for k in it["differs"])
    if bad:
        print(f"{l['pool']} {l['case']}: {len(bad)} of {len(items)} differ {dict(kinds)}")
        for it in bad[:ex]:
            print("   ", it["wire"]["path"][:160], it["differs"])
    else:
        print(f"{l['pool']} {l['case']}: 0 of {len(items)}")
