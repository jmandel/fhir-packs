#!/usr/bin/env python3
"""Build the fixed request lists (see RULES.md). usage: build_lists.py ENUM_DIR OUT.json"""
import json, random, sys, collections
SEED = "task56-2026-11-19"
CASES = "LK01 LK02 LK03 LK04 LK05 VC01 VC02 VC03 SS01 CM01 CM02 FS01 EX01 EX02 EX03 EX04 EX05 EX06 EX07 EX08".split()
enum_dir, out = sys.argv[1:3]
lists = []
for pool in ("published", "generated"):
    by = collections.defaultdict(set)
    for line in open(f"{enum_dir}/{pool}.ndjson"):
        r = json.loads(line)
        by[r["case"]].add(json.dumps(r["wire"], sort_keys=True))
    for case in CASES:
        u = sorted(by[case])
        random.Random(f"{SEED}|{pool}|{case}").shuffle(u)
        n = min(100, len(u) // 2)
        lists.append({"case": case, "pool": pool, "unique": len(u),
                      "L": [json.loads(x) for x in u[:n]], "L2": [json.loads(x) for x in u[n:2 * n]]})
        print(pool, case, "unique", len(u), "n", n)
json.dump({"seed": SEED, "lists": lists}, open(out, "w"))
